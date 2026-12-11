use anyhow::{Context, Result};
use poc_core::{ProspectSurface, ScoredChunk, VendorBlueprint};
use poc_verify::RuntimeEnv;
use serde_json::{Map, json};
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

use crate::SynthOutput;

pub async fn build(
    parent: &Path,
    surface: &ProspectSurface,
    blueprint: &VendorBlueprint,
    grounded: &[ScoredChunk],
    env: &RuntimeEnv,
    trials: usize,
) -> Result<SynthOutput> {
    let project = tempfile::Builder::new()
        .prefix(".poc-forge-")
        .tempdir_in(parent)?;
    write_project(project.path(), surface, blueprint, grounded, env)?;
    let run = poc_verify::verify(project.path(), surface, blueprint, trials, env).await?;
    Ok(SynthOutput {
        project,
        run,
        attempts: 0,
    })
}

fn write_project(
    dir: &Path,
    surface: &ProspectSurface,
    blueprint: &VendorBlueprint,
    grounded: &[ScoredChunk],
    env: &RuntimeEnv,
) -> Result<()> {
    let mut prompt = format!(
        "Summarize the documented integration surface for {}. Use the exact requested top-level JSON keys. Identify the authentication mechanism, cite documented HTTP methods and paths for primary endpoints where available, and flag integration risks or missing details. Use null for unknown facts.\nTask: {}\n",
        surface.domain, blueprint.integration_goal
    );
    let keys: BTreeSet<_> = blueprint
        .tracks()
        .iter()
        .flat_map(|name| blueprint.json_keys(name))
        .collect();
    writeln!(
        prompt,
        "Required top-level keys: {}",
        serde_json::to_string(&keys)?
    )?;
    for auth in &surface.auth_mechanisms {
        writeln!(prompt, "OpenAPI authentication: {auth}")?;
    }
    for endpoint in surface.openapi_endpoints.iter().take(20) {
        writeln!(
            prompt,
            "OpenAPI operation: {} {} ({})",
            endpoint.method, endpoint.path, endpoint.spec_url
        )?;
    }
    for url in &surface.mcp_endpoints {
        writeln!(prompt, "Discovered MCP URL: {url}")?;
    }
    let mut readme = format!("# Structured API evaluation for {}\n\n", surface.domain);
    for hit in grounded {
        let chunk = &hit.chunk;
        let excerpt: String = chunk.content.chars().take(1400).collect();
        writeln!(
            prompt,
            "\nSource: {}\n{}\n{excerpt}",
            chunk.url, chunk.heading
        )?;
        writeln!(readme, "- {} · SHA-256 {}", chunk.url, chunk.sha256)?;
    }

    let mut configs = Map::new();
    let mut endpoints = String::from("ENDPOINTS = {\n");
    let mut ordered = Vec::new();
    for name in blueprint.tracks() {
        let track = blueprint
            .track_config(name)
            .context("missing inference track")?;
        let address = match (&track.base_url_env, &track.base_url) {
            (Some(name), _) => format!("os.environ[{}]", serde_json::to_string(name)?),
            (_, Some(url)) => serde_json::to_string(url.as_str())?,
            _ => anyhow::bail!("inference track has no endpoint"),
        };
        writeln!(endpoints, "    \"{name}\": {address},")?;
        ordered.push(*name);
        configs.insert((*name).into(), json!({
            "api_key_env": track.api_key_env, "model": track.model,
            "input_tariff": track.input_cost_per_1m_usd, "output_tariff": track.output_cost_per_1m_usd,
            "required_json_keys": blueprint.json_keys(name),
        }));
    }
    endpoints.push_str("}\n");
    let config_literal = serde_json::to_string(&serde_json::to_string(&configs)?)?;
    let order_literal = serde_json::to_string(&ordered)?;
    let prompt_literal =
        serde_json::to_string(&env.redact(&poc_verify::scrub_document_examples(&prompt)?))?;
    let bench = format!(
        "{}\n{endpoints}CONFIGS = json.loads({config_literal})\nTRACKS = {{name: CONFIGS[name] for name in {order_literal}}}\nPROMPT = {prompt_literal}\n\nif __name__ == \"__main__\":\n    sys.exit(main())\n",
        include_str!("bench.py")
    );
    for (file, content) in [
        ("integration.py", include_str!("integration.py")),
        ("bench.py", &bench),
        ("README.md", &readme),
        (
            "pyproject.toml",
            "[project]\nname = \"prospect-evaluation\"\nversion = \"0.1.0\"\nrequires-python = \">=3.11\"\n[tool.uv]\npackage = false\n",
        ),
        (".gitignore", ".venv/\n.poc-index/\n__pycache__/\n"),
    ] {
        fs::write(dir.join(file), content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_project_passes_static_audit_with_two_tracks() -> Result<()> {
        let blueprint: VendorBlueprint = serde_json::from_value(json!({
            "name": "Showdown", "integration_goal": "Extract documented endpoints",
            "required_json_keys": ["auth_mechanism", "primary_endpoints"],
            "vendor": {"base_url":"https://api.groq.com/openai/v1", "api_key_env":"TEST_KEY", "model":"vendor-model"},
            "baseline": {"base_url":"https://generativelanguage.googleapis.com/v1beta/openai/", "api_key_env":"TEST_KEY", "model":"baseline-model"}
        }))?;
        let surface = ProspectSurface {
            domain: "test.invalid".into(),
            ..Default::default()
        };
        let env =
            RuntimeEnv::collect_with_secret(&blueprint, Some(("TEST_KEY", "disposable-value")))?;
        let dir = tempfile::tempdir()?;
        write_project(dir.path(), &surface, &blueprint, &[], &env)?;
        poc_verify::audit(dir.path(), &surface, &blueprint, &env)?;
        env.scan(dir.path())?;
        let script = fs::read_to_string(dir.path().join("bench.py"))?;
        assert!(script.contains(r#"["baseline","vendor"]"#));
        assert!(script.contains("primary_endpoints"));
        assert!(!script.contains("disposable-value"));
        Ok(())
    }
}
