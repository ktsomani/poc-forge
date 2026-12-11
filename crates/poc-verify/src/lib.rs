use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use poc_core::{
    AuditViolation, BaselineDelta, BenchReceipt, ChunkCitation, PROJECT_FILES, ProspectSurface,
    TrackStats, TrialRecord, VendorBlueprint, sha256,
};
use regex::{Regex, bytes::Regex as BytesRegex};
use rustpython_parser::{
    Parse,
    ast::{self, Visitor},
    text_size::TextRange,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};
use url::Url;
use walkdir::WalkDir;

const BUILTIN_CLIENTS: &[&str] = &["httpx", "requests", "urllib.request", "aiohttp"];
const BLOCKED_MODULES: &[&str] = &[
    "unittest",
    "faker",
    "responses",
    "respx",
    "httpretty",
    "vcr",
    "random",
    "importlib",
    "subprocess",
    "ctypes",
];
const PREFIXES: &str = r"(?-u:\b)(?:sk-|gsk_|ghp_|gho_|xoxb-|AIza)[A-Za-z0-9_-]*";
const MAX_CAPTURE_BYTES: u64 = 16 * 1024 * 1024;
const ESSENTIAL_ENV: &[&str] = &["PATH", "TEMP", "TMP", "HOME"];
#[cfg(windows)]
const WINDOWS_ENV: &[&str] = &[
    "SYSTEMROOT",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
];
#[cfg(not(windows))]
const WINDOWS_ENV: &[&str] = &[];

fn module_matches(name: &str, prefix: &str) -> bool {
    name == prefix
        || name
            .strip_prefix(prefix)
            .is_some_and(|suffix| suffix.starts_with('.'))
}

fn blocked_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']', '.']).to_ascii_lowercase();
    ["localhost", "example.com", "httpbin.org"]
        .iter()
        .any(|blocked| host == *blocked || host.ends_with(&format!(".{blocked}")))
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| !poc_index::validate_ip(ip))
}

fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("invalid endpoint URL"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|host| !blocked_host(host))
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "endpoint must be a public HTTP(S) URL without credentials, query, or fragment"
    );
    Ok(url)
}

pub fn validate_blueprint(blueprint: &VendorBlueprint) -> Result<()> {
    let names = blueprint.required_vars();
    ensure!(
        !blueprint.name.trim().is_empty() && !blueprint.integration_goal.trim().is_empty(),
        "blueprint name and integration goal must be present"
    );
    ensure!(
        blueprint
            .required_env_vars
            .iter()
            .collect::<BTreeSet<_>>()
            .len()
            == blueprint.required_env_vars.len(),
        "duplicate required environment variable"
    );
    let permitted = Regex::new(r"^[A-Z_][A-Z0-9_]*$")?;
    for name in &names {
        ensure!(
            permitted.is_match(name)
                && !name.starts_with("UV_")
                && !name.starts_with("PYTHON")
                && !name.starts_with("LD_")
                && !name.starts_with("DYLD_")
                && !name.starts_with("PIP_")
                && !ESSENTIAL_ENV.contains(name)
                && !WINDOWS_ENV.contains(name),
            "invalid or reserved environment variable name: {name}"
        );
    }
    let endpoints: BTreeSet<_> = blueprint.endpoint_vars().collect();
    for name in &endpoints {
        ensure!(
            names.contains(name),
            "endpoint variable {name} must appear in required_env_vars"
        );
    }
    for url in blueprint
        .urls
        .iter()
        .chain(blueprint.configured_tracks().flat_map(|track| &track.urls))
    {
        endpoint(url.as_str())?;
    }
    for cost in blueprint.estimated_cost_per_request_usd.iter().chain(
        blueprint
            .configured_tracks()
            .filter_map(|baseline| baseline.estimated_cost_per_request_usd.as_ref()),
    ) {
        ensure!(
            cost.is_finite() && *cost >= 0.0,
            "estimated request cost must be finite and nonnegative"
        );
    }
    if let Some(baseline) = &blueprint.baseline
        && !baseline.is_inference()
    {
        ensure!(
            !baseline.name.trim().is_empty() && !baseline.integration_goal.trim().is_empty(),
            "baseline name and integration goal must be present"
        );
    }
    ensure!(
        blueprint
            .baseline
            .as_ref()
            .is_none_or(|track| track.is_inference() == blueprint.vendor.is_some()),
        "head-to-head benchmarks must configure both tracks in the same format"
    );
    for (name, track) in blueprint
        .tracks()
        .iter()
        .filter_map(|name| blueprint.track_config(name).map(|track| (name, track)))
    {
        if *name == "baseline" && !track.is_inference() {
            continue;
        }
        ensure!(
            track
                .model
                .as_ref()
                .is_some_and(|model| !model.trim().is_empty()),
            "[{name}] requires a model"
        );
        ensure!(
            track.base_url.is_some() != track.base_url_env.is_some(),
            "[{name}] requires exactly one of base_url or base_url_env"
        );
        let api_key = track
            .api_key_env
            .as_deref()
            .context("inference track requires api_key_env")?;
        ensure!(
            !endpoints.contains(api_key),
            "a key variable cannot also supply an endpoint"
        );
        if let Some(url) = &track.base_url {
            ensure!(
                endpoint(url.as_str())?.scheme() == "https",
                "[{name}] base_url must use HTTPS"
            );
        }
        let tariffs = [track.input_cost_per_1m_usd, track.output_cost_per_1m_usd];
        ensure!(
            tariffs.iter().all(Option::is_none)
                || tariffs
                    .iter()
                    .all(|rate| rate.is_some_and(|value| value.is_finite() && value >= 0.0)),
            "[{name}] must provide both finite nonnegative tariff fields or omit both"
        );
    }
    ensure!(
        blueprint.tracks().iter().all(|name| blueprint
            .json_keys(name)
            .iter()
            .all(|key| !key.trim().is_empty())),
        "required_json_keys must contain nonempty names"
    );
    Ok(())
}

pub struct RuntimeEnv {
    values: BTreeMap<String, String>,
    secrets: Vec<String>,
    endpoint_names: BTreeSet<String>,
    endpoint_hosts: BTreeSet<String>,
    key_prefix: Regex,
    binary_prefix: BytesRegex,
}
impl RuntimeEnv {
    pub fn collect(blueprint: &VendorBlueprint) -> Result<Self> {
        Self::collect_with_secret(blueprint, None)
    }

    /// Add a credential to the redactor and expose it only through a declared blueprint variable.
    pub fn collect_with_secret(
        blueprint: &VendorBlueprint,
        supplied: Option<(&str, &str)>,
    ) -> Result<Self> {
        let supplied = supplied.filter(|(_, value)| !value.is_empty());
        let endpoint_names: BTreeSet<_> = blueprint.endpoint_vars().map(str::to_owned).collect();
        let mut values = BTreeMap::new();
        let mut secrets = Vec::new();
        let mut endpoint_hosts = BTreeSet::new();
        for name in blueprint.required_vars() {
            let value = supplied
                .filter(|(variable, _)| *variable == name)
                .map(|(_, value)| value.to_owned())
                .or_else(|| std::env::var(name).ok().filter(|value| !value.is_empty()))
                .with_context(|| format!("missing required environment variable {name}"))?;
            if endpoint_names.contains(name) {
                let url = endpoint(&value).with_context(|| format!("invalid value for {name}"))?;
                if blueprint
                    .configured_tracks()
                    .any(|track| track.base_url_env.as_deref() == Some(name))
                {
                    ensure!(
                        url.scheme() == "https",
                        "inference endpoint variable {name} must use HTTPS"
                    );
                }
                endpoint_hosts.insert(url.host_str().context("missing endpoint host")?.to_owned());
            } else {
                secrets.push(value.clone());
            }
            values.insert(name.to_owned(), value);
        }
        for name in [
            "POC_SYNTH_API_KEY",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "OPENROUTER_API_KEY",
            "GROQ_API_KEY",
            "GEMINI_API_KEY",
            "GITHUB_TOKEN",
        ] {
            if let Ok(value) = std::env::var(name)
                && !value.is_empty()
            {
                secrets.push(value);
            }
        }
        if let Some((_, value)) = supplied {
            secrets.push(value.to_owned());
        }
        secrets.sort_unstable();
        secrets.dedup();
        secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Ok(Self {
            values,
            secrets,
            endpoint_names,
            endpoint_hosts,
            key_prefix: Regex::new(PREFIXES)?,
            binary_prefix: BytesRegex::new(PREFIXES)?,
        })
    }

    pub fn redact(&self, text: &str) -> String {
        let mut clean = text.to_owned();
        for secret in &self.secrets {
            clean = clean.replace(secret, "[redacted]");
        }
        self.key_prefix
            .replace_all(&clean, "[redacted]")
            .into_owned()
    }

    fn contains_secret(&self, bytes: &[u8]) -> bool {
        self.binary_prefix.is_match(bytes)
            || self.secrets.iter().any(|secret| {
                bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes())
            })
    }

    pub fn scan(&self, dir: &Path) -> Result<()> {
        for item in WalkDir::new(dir) {
            let item = item?;
            ensure!(
                !item.file_type().is_symlink(),
                "symlinks are forbidden in the benchmark directory"
            );
            if item.file_type().is_file() {
                ensure!(
                    item.metadata()?.len() <= 16 * 1024 * 1024,
                    "file exceeds secret scanner limit"
                );
                ensure!(
                    !self.contains_secret(item.path().as_os_str().as_encoded_bytes())
                        && !self.contains_secret(&fs::read(item.path())?),
                    "secret scan failed for {}",
                    self.redact(&item.path().display().to_string())
                );
            }
        }
        Ok(())
    }
}

struct PythonAudit<'a> {
    file: &'a str,
    allowed_hosts: &'a BTreeSet<String>,
    env_hosts: &'a BTreeSet<String>,
    allowed_imports: &'a [String],
    client: bool,
    grounded_host: bool,
    violations: Vec<AuditViolation>,
}

impl PythonAudit<'_> {
    fn violation(&mut self, rule: &str, detail: &str) {
        self.violations.push(AuditViolation {
            file: self.file.into(),
            rule: rule.into(),
            detail: detail.into(),
        });
    }

    fn imported(&mut self, name: &str) {
        if BLOCKED_MODULES
            .iter()
            .any(|prefix| module_matches(name, prefix))
        {
            self.violation("prohibited_import", name);
        }
        let allowed = BUILTIN_CLIENTS
            .iter()
            .any(|prefix| module_matches(name, prefix))
            || self
                .allowed_imports
                .iter()
                .any(|prefix| module_matches(name, prefix));
        self.client |= allowed;
    }

    fn name(&mut self, name: &str) {
        if matches!(
            name,
            "MagicMock"
                | "monkeypatch"
                | "sleep"
                | "uniform"
                | "gauss"
                | "randint"
                | "MockTransport"
                | "ASGITransport"
                | "WSGITransport"
                | "__import__"
                | "exec"
                | "eval"
        ) {
            self.violation("prohibited_symbol", name);
        }
    }
}

fn numeric_literal(expr: &ast::Expr) -> bool {
    match expr {
        ast::Expr::Constant(node) => {
            matches!(node.value, ast::Constant::Int(_) | ast::Constant::Float(_))
        }
        ast::Expr::UnaryOp(node) => numeric_literal(&node.operand),
        _ => false,
    }
}

impl Visitor for PythonAudit<'_> {
    fn visit_stmt_import(&mut self, node: ast::StmtImport) {
        for alias in node.names {
            self.imported(alias.name.as_str());
        }
    }

    fn visit_stmt_import_from(&mut self, node: ast::StmtImportFrom) {
        if node.level.is_some_and(|level| level.to_u32() > 0) {
            return;
        }
        if let Some(module) = node.module {
            self.imported(module.as_str());
            for alias in node.names {
                self.imported(&format!("{module}.{}", alias.name));
                self.name(alias.name.as_str());
            }
        }
    }

    fn visit_expr_name(&mut self, node: ast::ExprName) {
        self.name(node.id.as_str());
    }

    fn visit_expr_attribute(&mut self, node: ast::ExprAttribute) {
        self.name(node.attr.as_str());
        self.generic_visit_expr_attribute(node);
    }

    fn visit_expr_constant(&mut self, node: ast::ExprConstant) {
        let value = match &node.value {
            ast::Constant::Str(value) => value.as_str(),
            ast::Constant::Bytes(value) => std::str::from_utf8(value).unwrap_or_default(),
            _ => return,
        };
        if is_hash(value) {
            self.violation(
                "synthetic_digest",
                "literal 64-character hexadecimal digest",
            );
        }
        if let Ok(url) = Url::parse(value)
            && matches!(url.scheme(), "https" | "http")
            && let Some(host) = url.host_str()
        {
            if blocked_host(host) {
                self.violation("prohibited_host", "loopback, private, or dummy address");
            } else if self.allowed_hosts.contains(host) {
                self.grounded_host = true;
            } else {
                self.violation(
                    "ungrounded_host",
                    "HTTP(S) host absent from verified inputs",
                );
            }
        }
        if self.allowed_hosts.contains(value) {
            self.grounded_host = true;
        }
    }

    fn visit_expr_subscript(&mut self, node: ast::ExprSubscript) {
        if let ast::Expr::Attribute(attribute) = node.value.as_ref()
            && attribute.attr.as_str() == "environ"
            && let ast::Expr::Name(module) = attribute.value.as_ref()
            && module.id.as_str() == "os"
            && let ast::Expr::Constant(constant) = node.slice.as_ref()
            && let ast::Constant::Str(name) = &constant.value
            && self.env_hosts.contains(name)
        {
            self.grounded_host = true;
        }
        self.generic_visit_expr_subscript(node);
    }

    fn visit_expr_list(&mut self, node: ast::ExprList) {
        if node.elts.len() > 1 && node.elts.iter().all(numeric_literal) {
            self.violation(
                "hardcoded_numeric_series",
                "literal numeric list can supply synthetic latencies",
            );
        }
        self.generic_visit_expr_list(node);
    }

    fn visit_expr_tuple(&mut self, node: ast::ExprTuple) {
        if node.elts.len() > 1 && node.elts.iter().all(numeric_literal) {
            self.violation(
                "hardcoded_numeric_series",
                "literal numeric tuple can supply synthetic latencies",
            );
        }
        self.generic_visit_expr_tuple(node);
    }

    fn visit_keyword(&mut self, node: ast::Keyword<TextRange>) {
        self.visit_expr(node.value);
    }
}

pub fn project_paths(dir: &Path) -> Result<BTreeMap<String, String>> {
    PROJECT_FILES
        .into_iter()
        .map(|name| {
            let path = dir.join(name);
            let metadata =
                fs::symlink_metadata(&path).with_context(|| format!("missing {name}"))?;
            ensure!(
                metadata.file_type().is_file()
                    && metadata.len() > 0
                    && metadata.len() <= 1024 * 1024,
                "{name} must be a nonempty regular file up to 1 MiB"
            );
            Ok((name.to_owned(), sha256(fs::read(path)?)))
        })
        .collect()
}

const DUMMY_HOSTS: &str = r"(?i)(?:\b(?:localhost|127(?:\.[0-9]{1,3}){3}|0\.0\.0\.0|example\.com|httpbin\.org)\b|::1(?:$|[^0-9a-f]))";

pub fn scrub_document_examples(text: &str) -> Result<String> {
    Ok(Regex::new(DUMMY_HOSTS)?
        .replace_all(text, "[example host omitted]")
        .into_owned())
}

pub fn audit(
    dir: &Path,
    surface: &ProspectSurface,
    blueprint: &VendorBlueprint,
    env: &RuntimeEnv,
) -> Result<()> {
    project_paths(dir)?;
    let toml: toml::Value = toml::from_str(&fs::read_to_string(dir.join("pyproject.toml"))?)?;
    ensure!(
        toml.get("tool")
            .and_then(|tool| tool.get("uv"))
            .and_then(|uv| uv.get("package"))
            .and_then(toml::Value::as_bool)
            == Some(false),
        "pyproject.toml requires [tool.uv] package = false"
    );
    ensure!(
        toml.get("project")
            .and_then(|project| project.get("requires-python"))
            .and_then(toml::Value::as_str)
            == Some(">=3.11"),
        "pyproject.toml requires requires-python = \">=3.11\""
    );
    let ignore = fs::read_to_string(dir.join(".gitignore"))?;
    for path in [".venv/", ".poc-index/", "__pycache__/"] {
        ensure!(
            ignore.lines().any(|line| line.trim() == path),
            ".gitignore must include {path}"
        );
    }
    let banned_host = Regex::new(DUMMY_HOSTS)?;
    let mut allowed_hosts = env.endpoint_hosts.clone();
    for url in surface
        .technical_urls
        .iter()
        .chain(
            surface
                .openapi_endpoints
                .iter()
                .map(|entry| &entry.spec_url),
        )
        .chain(blueprint.urls.iter())
        .chain(
            blueprint
                .configured_tracks()
                .flat_map(|track| track.urls.iter().chain(track.base_url.iter())),
        )
    {
        if let Some(host) = url.host_str() {
            allowed_hosts.insert(host.into());
        }
    }
    if !surface.domain.is_empty() {
        allowed_hosts.insert(surface.domain.clone());
    }
    let (mut client, mut grounded_host, mut violations) = (false, false, Vec::new());
    for entry in WalkDir::new(dir).into_iter().filter_entry(|item| {
        !matches!(
            item.file_name().to_str(),
            Some(".git" | ".venv" | "__pycache__")
        )
    }) {
        let entry = entry?;
        ensure!(
            !entry.file_type().is_symlink(),
            "symlinks are forbidden in the benchmark directory"
        );
        if entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
            && entry.file_type().is_file()
        {
            ensure!(
                entry.metadata()?.len() <= 1024 * 1024,
                "Python source exceeds the audit limit"
            );
            let file = entry.path().strip_prefix(dir)?.to_string_lossy();
            let source = fs::read_to_string(entry.path())?;
            let tree =
                ast::Suite::parse(&source, &file).map_err(|error| anyhow::anyhow!("{error}"))?;
            let mut state = PythonAudit {
                file: &file,
                allowed_hosts: &allowed_hosts,
                env_hosts: &env.endpoint_names,
                allowed_imports: &blueprint.allowed_imports,
                client: false,
                grounded_host: false,
                violations: Vec::new(),
            };
            if banned_host.is_match(&source) {
                state.violation(
                    "prohibited_host",
                    "loopback or dummy address in Python source",
                );
            }
            for statement in tree {
                state.visit_stmt(statement);
            }
            client |= state.client;
            grounded_host |= state.grounded_host;
            violations.extend(state.violations);
        }
    }
    for (missing, rule, detail) in [
        (
            !client,
            "missing_client",
            "import a real HTTP client or an allowed vendor SDK",
        ),
        (
            !grounded_host,
            "missing_grounded_host",
            "use a verified HTTP(S) host or os.environ[ENDPOINT_VAR]",
        ),
    ] {
        if missing {
            violations.push(AuditViolation {
                file: "project".into(),
                rule: rule.into(),
                detail: detail.into(),
            });
        }
    }
    ensure!(
        violations.is_empty(),
        "static audit failed: {}",
        serde_json::to_string(&violations)?
    );
    Ok(())
}

fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_inference_trial(record: &TrialRecord, blueprint: &VendorBlueprint) -> Result<()> {
    let keys = blueprint.json_keys(&record.track);
    let config = blueprint
        .track_config(&record.track)
        .filter(|track| track.is_inference());
    if config.is_none() && keys.is_empty() {
        ensure!(
            record.cost_usd.is_some(),
            "legacy trial must report cost_usd"
        );
        return Ok(());
    }
    let valid = record
        .schema_valid
        .context("missing per-trial schema result")?;
    let preview: serde_json::Value = serde_json::from_str(&record.sample_preview)
        .context("structured response preview must be valid JSON")?;
    let object = preview
        .as_object()
        .context("structured response preview must be a JSON object")?;
    if valid {
        ensure!(
            (200..300).contains(&record.status) && keys.iter().all(|key| object.contains_key(*key)),
            "schema pass is inconsistent with response status or required preview fields"
        );
    }
    let tokens = record.prompt_tokens.zip(record.completion_tokens);
    ensure!(
        !(200..300).contains(&record.status) || tokens.is_some(),
        "successful inference must report both token counts"
    );
    let estimated = config.and_then(|config| {
        tokens.and_then(|(prompt, completion)| config.estimate(prompt, completion))
    });
    ensure!(
        match (estimated, record.estimated_cost_usd) {
            (None, None) => true,
            (Some(expected), Some(actual)) =>
                (expected - actual).abs() <= 1e-10 * expected.abs().max(1.0),
            _ => false,
        },
        "trial estimate disagrees with the configured tariff and measured token usage"
    );
    Ok(())
}

pub fn validate_trials(
    records: &[TrialRecord],
    tracks: &[&str],
    n: usize,
    elapsed_ms: f64,
) -> Result<Vec<TrackStats>> {
    let expected = n
        .checked_mul(tracks.len())
        .context("trial count overflow")?;
    ensure!(
        n > 0 && records.len() == expected,
        "expected {expected} trial records, received {}",
        records.len()
    );
    ensure!(
        elapsed_ms.is_finite() && elapsed_ms > 0.0,
        "invalid wall-clock elapsed time"
    );
    let mut sum = 0.0;
    let mut stats = Vec::new();
    for (track, trials) in tracks.iter().zip(records.chunks_exact(n)) {
        let mut success = 0;
        let mut latencies = Vec::new();
        for (index, record) in trials.iter().enumerate() {
            ensure!(
                record.track == *track && record.trial == index + 1,
                "expected {track} trial {}, found {} trial {}",
                index + 1,
                record.track,
                record.trial
            );
            ensure!(
                (100..=599).contains(&record.status)
                    && record.bytes > 0
                    && is_hash(&record.sha256)
                    && record.sample_preview.chars().count()
                        <= if record.schema_valid.is_some()
                            || record.prompt_tokens.is_some()
                            || record.completion_tokens.is_some()
                        {
                            1600
                        } else {
                            240
                        }
                    && record.latency_ms.is_finite()
                    && record.latency_ms > 0.0
                    && [record.cost_usd, record.estimated_cost_usd]
                        .into_iter()
                        .flatten()
                        .all(|value| value.is_finite() && value >= 0.0),
                "invalid {track} trial {}",
                record.trial
            );
            success += usize::from((200..300).contains(&record.status));
            sum += record.latency_ms;
            latencies.push(record.latency_ms);
        }
        ensure!(
            success * 100 / n >= 95,
            "{track} success rate below 95% ({success}/{n})"
        );
        latencies.sort_by(f64::total_cmp);
        let mean = latencies.iter().sum::<f64>() / n as f64;
        let variance = latencies
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / n as f64;
        ensure!(
            n < 5 || (latencies.first() != latencies.last() && variance > 0.0),
            "{track} latency variance is zero"
        );
        let percentile = |percent: usize| latencies[(percent * n).div_ceil(100) - 1];
        let mean_of = |field: fn(&TrialRecord) -> Option<f64>| {
            trials
                .iter()
                .map(field)
                .try_fold(0.0, |sum, value| Some(sum + value?))
                .map(|sum| sum / n as f64)
        };
        let normalized_cost = mean_of(|trial| trial.cost_usd).map(|mean| mean * 1000.0);
        let estimated = mean_of(|trial| trial.estimated_cost_usd).map(|mean| mean * 1000.0);
        ensure!(
            normalized_cost
                .into_iter()
                .chain(estimated)
                .all(f64::is_finite),
            "{track} trial cost overflow"
        );
        stats.push(TrackStats {
            track: (*track).into(),
            p50_ms: percentile(50),
            p95_ms: percentile(95),
            p99_ms: percentile(99),
            mean_ms: mean,
            success_rate: success as f64 / n as f64,
            cost_per_1000_usd: normalized_cost,
            schema_pass_rate: mean_of(|trial| {
                trial.schema_valid.map(|valid| f64::from(u8::from(valid)))
            }),
            avg_prompt_tokens: mean_of(|trial| trial.prompt_tokens.map(|tokens| tokens as f64)),
            avg_completion_tokens: mean_of(|trial| {
                trial.completion_tokens.map(|tokens| tokens as f64)
            }),
            est_cost_per_1k_usd: estimated,
            zero_tariff: None,
        });
    }
    ensure!(
        sum <= elapsed_ms * 1.05,
        "sum of sequential latencies {sum:.3}ms exceeds wall clock {elapsed_ms:.3}ms by more than 5%"
    );
    Ok(stats)
}

async fn capture(reader: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    reader
        .take(MAX_CAPTURE_BYTES + 1)
        .read_to_end(&mut output)
        .await?;
    ensure!(
        output.len() as u64 <= MAX_CAPTURE_BYTES,
        "subprocess output exceeded 16 MiB"
    );
    Ok(output)
}

pub struct VerifiedRun {
    pub elapsed_ms: f64,
    pub tracks: Vec<TrackStats>,
    pub trials: Vec<TrialRecord>,
    pub file_sha256: BTreeMap<String, String>,
}

pub async fn verify(
    dir: &Path,
    surface: &ProspectSurface,
    blueprint: &VendorBlueprint,
    n: usize,
    env: &RuntimeEnv,
) -> Result<VerifiedRun> {
    ensure!((1..=1000).contains(&n), "trials must be between 1 and 1000");
    audit(dir, surface, blueprint, env)?;
    env.scan(dir)?;
    let file_sha256 = project_paths(dir)?;
    let project = tempfile::tempdir()?;
    for name in PROJECT_FILES {
        fs::copy(dir.join(name), project.path().join(name))?;
    }
    ensure!(
        project_paths(project.path())? == file_sha256,
        "project modified during audit"
    );
    let venv = tempfile::tempdir()?;
    let mut command = Command::new("uv");
    command
        .current_dir(project.path())
        .args(["run", "--project"])
        .arg(project.path())
        .args([
            "--no-config",
            "python",
            "bench.py",
            "--trials",
            &n.to_string(),
        ])
        .env_clear()
        .env("UV_PROJECT_ENVIRONMENT", venv.path().join("venv"))
        .envs(
            ESSENTIAL_ENV
                .iter()
                .chain(WINDOWS_ENV)
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
        )
        .envs(&env.values)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let start = Instant::now();
    let mut child = command.spawn().context("could not start uv")?;
    let output = child.stdout.take().context("missing uv stdout")?;
    let errors = child.stderr.take().context("missing uv stderr")?;
    let (status, stdout, stderr) = tokio::time::timeout(Duration::from_secs(90), async {
        tokio::try_join!(
            async { Ok::<_, anyhow::Error>(child.wait().await?) },
            capture(output),
            capture(errors)
        )
    })
    .await
    .context("uv benchmark exceeded 90 seconds")??;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if env.contains_secret(&stdout) || env.contains_secret(&stderr) {
        bail!("secret scan failed for subprocess output");
    }
    ensure!(
        status.success(),
        "uv exited {status}: {}",
        env.redact(&String::from_utf8_lossy(&stderr))
    );
    let trials = std::str::from_utf8(&stdout)?
        .lines()
        .enumerate()
        .map(|(line, json)| {
            serde_json::from_str(json)
                .with_context(|| format!("invalid JSONL record on line {}", line + 1))
        })
        .collect::<Result<Vec<TrialRecord>>>()?;
    for record in &trials {
        ensure!(
            !env.contains_secret(record.sample_preview.as_bytes()),
            "secret scan failed for decoded response preview"
        );
        validate_inference_trial(record, blueprint)?;
    }
    let mut tracks =
        validate_trials(&trials, blueprint.tracks(), n, elapsed_ms).with_context(|| {
            format!(
                "benchmark stderr: {}",
                env.redact(&String::from_utf8_lossy(&stderr))
            )
        })?;
    for stats in &mut tracks {
        let config = blueprint.track_config(&stats.track);
        stats.zero_tariff = config
            .and_then(|track| {
                track
                    .input_cost_per_1m_usd
                    .zip(track.output_cost_per_1m_usd)
            })
            .map(|(input, output)| input == 0.0 && output == 0.0)
            .or_else(|| {
                let flat = if stats.track == "baseline" {
                    config.and_then(|track| track.estimated_cost_per_request_usd)
                } else {
                    blueprint.estimated_cost_per_request_usd
                };
                flat.map(|rate| rate == 0.0)
            });
    }
    env.scan(project.path())?;
    env.scan(dir)?;
    ensure!(
        project_paths(project.path())? == file_sha256 && project_paths(dir)? == file_sha256,
        "benchmark modified project inputs during verification"
    );
    Ok(VerifiedRun {
        elapsed_ms,
        tracks,
        trials,
        file_sha256,
    })
}

pub fn build_receipt(
    run: VerifiedRun,
    domain: String,
    vendor: String,
    blueprint_sha256: String,
    surface_sha256: String,
    grounded_chunks: Vec<ChunkCitation>,
) -> BenchReceipt {
    let baseline_vs_vendor = match run.tracks.as_slice() {
        [baseline, vendor] => Some(BaselineDelta {
            p50_ms: vendor.p50_ms - baseline.p50_ms,
            p95_ms: vendor.p95_ms - baseline.p95_ms,
            p99_ms: vendor.p99_ms - baseline.p99_ms,
            success_rate: vendor.success_rate - baseline.success_rate,
            cost_per_1000_usd: vendor
                .cost_per_1000_usd
                .zip(baseline.cost_per_1000_usd)
                .map(|(vendor, baseline)| vendor - baseline),
        }),
        _ => None,
    };
    let comparison = match run.tracks.as_slice() {
        [baseline, vendor] => Some(poc_core::Comparison {
            p50_speedup: baseline.p50_ms / vendor.p50_ms,
            p95_speedup: baseline.p95_ms / vendor.p95_ms,
            cost_delta_pct: vendor
                .est_cost_per_1k_usd
                .zip(baseline.est_cost_per_1k_usd)
                .or_else(|| vendor.cost_per_1000_usd.zip(baseline.cost_per_1000_usd))
                .filter(|(_, baseline)| *baseline > 0.0)
                .map(|(vendor, baseline)| 100.0 * (vendor - baseline) / baseline),
            schema_delta_pct: vendor
                .schema_pass_rate
                .zip(baseline.schema_pass_rate)
                .map(|(vendor, baseline)| 100.0 * (vendor - baseline)),
        }),
        _ => None,
    };
    BenchReceipt {
        timestamp_utc: Utc::now(),
        prospect_domain: domain,
        vendor_name: vendor,
        blueprint_sha256,
        surface_sha256,
        grounded_chunks,
        elapsed_ms: run.elapsed_ms,
        tracks: run.tracks,
        baseline_vs_vendor,
        comparison,
        prospect_surface: None,
        vendor_track_name: None,
        baseline_track_name: None,
        trials: run.trials,
        file_sha256: run.file_sha256,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blueprint() -> VendorBlueprint {
        VendorBlueprint {
            name: "API".into(),
            integration_goal: "Parse schema".into(),
            allowed_imports: vec![],
            required_env_vars: vec![],
            urls: vec![],
            endpoint_env_vars: vec![],
            estimated_cost_per_request_usd: None,
            required_json_keys: vec![],
            vendor: None,
            baseline: None,
        }
    }

    fn fixture() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        for (name, body) in [
            (
                "pyproject.toml",
                "[project]\nrequires-python = \">=3.11\"\n[tool.uv]\npackage = false\n",
            ),
            (".gitignore", ".venv/\n.poc-index/\n__pycache__/\n"),
            ("README.md", "Fixture"),
            (
                "integration.py",
                "import httpx\nSERVICE = 'https://service.invalid/v1'\n",
            ),
            ("bench.py", "from integration import SERVICE\n"),
        ] {
            fs::write(dir.path().join(name), body)?;
        }
        Ok(dir)
    }

    fn audit_fixture(dir: &Path) -> Result<()> {
        let config = blueprint();
        let surface = ProspectSurface {
            domain: "service.invalid".into(),
            ..Default::default()
        };
        audit(dir, &surface, &config, &RuntimeEnv::collect(&config)?)
    }

    fn assert_python_rejected(script: &str, rule: &str) -> Result<()> {
        let dir = fixture()?;
        fs::write(dir.path().join("bench.py"), script)?;
        let error = audit_fixture(dir.path())
            .err()
            .context("invalid script accepted")?;
        assert!(error.to_string().contains(rule), "{error}");
        Ok(())
    }

    #[test]
    fn accepts_grounded_client_and_rejects_mock_and_synthetic_literals() -> Result<()> {
        audit_fixture(fixture()?.path())?;
        for (script, rule) in [
            (
                "from unittest.mock import MagicMock as bench\nbench()\n",
                "prohibited_import",
            ),
            ("latencies = [10.1, 20.3, 5.2]", "hardcoded_numeric_series"),
            (
                "digest = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'",
                "synthetic_digest",
            ),
        ] {
            assert_python_rejected(script, rule)?;
        }
        Ok(())
    }

    #[test]
    fn rejects_called_sleep_imported_under_an_alias() -> Result<()> {
        assert_python_rejected(
            "from time import sleep as s\n\ndef run():\n    s(0.2)\n",
            "prohibited_symbol",
        )
    }

    #[test]
    fn rejects_loopback_even_when_a_grounded_host_is_also_present() -> Result<()> {
        assert_python_rejected(
            "from integration import SERVICE\n\ndef run():\n    return 'http://127.0.0.1:4444'\n",
            "prohibited_host",
        )
    }

    fn valid_trials() -> Vec<TrialRecord> {
        (1..=5)
            .map(|trial| TrialRecord {
                track: "vendor".into(),
                trial,
                status: 200,
                latency_ms: 180.0 + trial as f64,
                bytes: 7,
                sha256: sha256("payload"),
                sample_preview: "payload".into(),
                cost_usd: Some(0.003),
                schema_valid: None,
                prompt_tokens: None,
                completion_tokens: None,
                estimated_cost_usd: None,
            })
            .collect()
    }

    #[test]
    fn rejects_latency_sum_over_wall_clock_tolerance() -> Result<()> {
        let records = valid_trials();
        assert_eq!(
            validate_trials(&records, &["vendor"], 5, 900.0)?[0].p95_ms,
            185.0
        );
        let error = validate_trials(&records, &["vendor"], 5, 800.0)
            .err()
            .context("accepted sum above wall clock")?;
        assert!(
            error.to_string().contains("sum of sequential latencies"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn rejects_zero_variance_even_when_latencies_fit_wall_clock() -> Result<()> {
        let mut records = valid_trials();
        for record in &mut records {
            record.latency_ms = 184.0;
        }
        let error = validate_trials(&records, &["vendor"], 5, 1000.0)
            .err()
            .context("accepted constant latencies")?;
        assert!(
            error.to_string().contains("latency variance is zero"),
            "{error}"
        );
        Ok(())
    }

    fn assert_secret_rejected(dir: &Path, env: &RuntimeEnv, secret: &str) -> Result<()> {
        fs::write(dir.join("bad.bin"), format!("\0{secret}\0"))?;
        let error = env.scan(dir).err().context("secret accepted")?.to_string();
        assert!(error.contains("secret scan failed"), "{error}");
        assert!(!error.contains(secret));
        Ok(())
    }

    #[test]
    fn rejects_exact_env_secret_without_a_standard_key_prefix() -> Result<()> {
        let dir = fixture()?;
        let mut env = RuntimeEnv::collect(&blueprint())?;
        let secret = "unique-sensitive-value";
        env.values.insert("VENDOR_API_KEY".into(), secret.into());
        env.secrets.push(secret.into());
        env.scan(dir.path())?;
        assert_secret_rejected(dir.path(), &env, secret)
    }

    #[test]
    fn saved_secret_reaches_only_an_explicitly_declared_benchmark_variable() -> Result<()> {
        let name = "OPENROUTER_API_KEY";
        let secret = "saved-credential-without-key-prefix";
        let mut config = blueprint();
        let env = RuntimeEnv::collect_with_secret(&config, Some((name, secret)))?;
        assert!(!env.values.contains_key(name));
        assert_eq!(env.redact(secret), "[redacted]");

        config.required_env_vars.push(name.into());
        let env = RuntimeEnv::collect_with_secret(&config, Some((name, secret)))?;
        assert_eq!(env.values.get(name).map(String::as_str), Some(secret));
        assert_eq!(env.redact(secret), "[redacted]");
        Ok(())
    }

    #[test]
    fn evaluates_tokens_tariff_and_schema_in_a_head_to_head_receipt() -> Result<()> {
        let config: VendorBlueprint = serde_json::from_value(serde_json::json!({
            "name":"Comparison","integration_goal":"Extract endpoints",
            "required_json_keys":["endpoints"],
            "vendor":{"base_url":"https://api.groq.com/openai/v1","api_key_env":"GROQ_API_KEY","model":"vendor","input_cost_per_1m_usd":1.0,"output_cost_per_1m_usd":2.0},
            "baseline":{"base_url":"https://generativelanguage.googleapis.com/v1beta/openai/","api_key_env":"GEMINI_API_KEY","model":"baseline","input_cost_per_1m_usd":2.0,"output_cost_per_1m_usd":4.0}
        }))?;
        validate_blueprint(&config)?;
        let mut trials = Vec::new();
        for track in config.tracks() {
            let mut trial = valid_trials().remove(0);
            trial.track = (*track).to_owned();
            let baseline = *track == "baseline";
            trial.latency_ms = if baseline { 200.0 } else { 100.0 };
            trial.schema_valid = Some(!baseline);
            trial.sample_preview = if baseline {
                "{}"
            } else {
                r#"{"endpoints":[]}"#
            }
            .into();
            trial.prompt_tokens = Some(100);
            trial.completion_tokens = Some(50);
            trial.estimated_cost_usd = Some(if baseline { 0.0004 } else { 0.0002 });
            validate_inference_trial(&trial, &config)?;
            trials.push(trial);
        }
        let mut invalid = trials[1].clone();
        invalid.sample_preview = "{}".into();
        assert!(validate_inference_trial(&invalid, &config).is_err());
        invalid.sample_preview = trials[1].sample_preview.clone();
        invalid.estimated_cost_usd = Some(0.0);
        assert!(validate_inference_trial(&invalid, &config).is_err());
        let tracks = validate_trials(&trials, config.tracks(), 1, 350.0)?;
        let receipt = build_receipt(
            VerifiedRun {
                elapsed_ms: 350.0,
                tracks,
                trials,
                file_sha256: BTreeMap::new(),
            },
            "test.invalid".into(),
            "Comparison".into(),
            String::new(),
            String::new(),
            Vec::new(),
        );
        let comparison = receipt.comparison.context("missing comparison")?;
        assert_eq!(comparison.p95_speedup, 2.0);
        assert_eq!(comparison.cost_delta_pct, Some(-50.0));
        assert_eq!(comparison.schema_delta_pct, Some(100.0));
        assert_eq!(receipt.tracks[1].avg_completion_tokens, Some(50.0));
        Ok(())
    }

    #[test]
    fn rejects_key_prefixes_without_registered_env_values() -> Result<()> {
        let dir = fixture()?;
        let env = RuntimeEnv::collect(&blueprint())?;
        for secret in [
            "sk-fixture",
            "ghp_fixture",
            "gho_fixture",
            "xoxb-fixture",
            "AIzaFixture",
        ] {
            assert_secret_rejected(dir.path(), &env, secret)?;
        }
        Ok(())
    }
}
