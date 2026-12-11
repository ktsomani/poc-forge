# poc-forge

[![Rust checks](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml)

Turn public API documentation and a vendor TOML blueprint into a Python benchmark project with a local BM25 index, a SHA-256 receipt, and a standalone Evidence Card.

[Browse live examples](examples/README.md) for Resend, Stripe, and Supabase.

## Build

Rust edition 2024. The workspace CI runs the default build and checks on Windows MSVC, Linux, and macOS. Reqwest uses the platform TLS backend. Linux builds use the distribution's OpenSSL development package and pkg-config through native-tls. For live verification install uv and Python 3.11 or newer.

```shell
cargo install --locked --path crates/poc-cli
poc-forge doctor --vendor blueprints/llm_gateway.toml
```

## Probe and search

Use a public DNS domain. Supply `--github` for a known GitHub organization. An optional `GITHUB_TOKEN` raises the GitHub API rate limit.

```shell
poc-forge probe resend.com --cache-dir .cache/resend --out surface.json
poc-forge search --index .cache/resend --query "authentication API key" --top-k 5 --json
poc-forge forge --prospect resend.com --vendor blueprints/llm_gateway.toml --cache-dir .cache/resend --dry-run
```

The cache contains `surface.json` and `.poc-index/chunks.jsonl` alongside the Tantivy segments. Use `--fresh` to refresh public sources. Dry runs use the crawler and local index. They estimate benchmark charges when the blueprint provides per-request costs for every track. The optional `poc-index/neural` feature uses fastembed, downloads embedding model assets, and applies reciprocal rank fusion to the top 25 BM25 results.

## Forge and rerun

On Windows, pass `--openrouter` to use the OpenRouter free-model router for synthesis. The first live run prompts for a masked key, checks it with OpenRouter, and saves it under `poc-forge.openrouter` in Windows Credential Manager. Later runs with `--openrouter` use the saved key.

```powershell
$env:PUBLIC_REPO_URL = "https://api.github.com/repos/resend/resend-python"
poc-forge forge --openrouter --prospect resend.com --vendor blueprints/github_public.toml --trials 10 --out forge-out
```

Use `poc-forge doctor --openrouter` to check that a key is available. To replace the stored key, add `--replace-openrouter-key` to a live `forge --openrouter` run. For automation or other platforms, set `OPENROUTER_API_KEY`. That environment variable takes precedence over the stored key on ordinary runs. Set `POC_SYNTH_MODEL` only if you want to select a different synthesis model.

Choose a blueprint and configure its exact required environment variables. For the gateway starter, set `OPENAI_BASE_URL` and `OPENAI_API_KEY`, then confirm the model identifier and billing configuration in the TOML. The starter accepts a billed amount from the gateway or a documented tariff supplied in the blueprint. Set `POC_SYNTH_API_KEY` to use a separate synthesis credential. Synthesis defaults to OpenAI and accepts `POC_SYNTH_PROVIDER=anthropic`, `POC_SYNTH_BASE_URL`, and `POC_SYNTH_MODEL`. The respective provider key is the fallback when `POC_SYNTH_API_KEY` is absent.

```shell
poc-forge forge --prospect resend.com --vendor blueprints/llm_gateway.toml --trials 20 --out forge-out
poc-forge verify --dir forge-out --vendor blueprints/llm_gateway.toml --trials 10
```

The forge command takes a new output directory and publishes it after verification. Open `evidence.html` in a browser or read `AE_BRIEF.md`. `receipt.json` records per-track nearest-rank percentiles, success rate, reported costs, output file digests, source digests, and raw response digests reported by the benchmark. Compare its SHA-256 digest to the Evidence Card stamp to check receipt integrity. The stamp is an unkeyed content digest. `verify` reruns the static and live checks and prints current track statistics. If a receipt exists, it checks the blueprint and project file digests first.

For OpenAI-compatible models that support JSON mode, set `POC_SYNTH_JSON_MODE=1` to request a JSON object at the provider. The synthesis HTTP timeout defaults to 90 seconds. Set `POC_SYNTH_TIMEOUT_SECS` to a value up to 300 for slower providers.

Generated Python runs with the user's OS permissions in a temporary project with an allowlisted environment and a separate uv environment. Use scoped benchmark credentials and trusted blueprints. The static audit rejects known mocking and fabrication patterns. The verifier measures total subprocess wall time independently and rejects impossible aggregate timing, constant latency across five or more trials, malformed digests, and detected secrets. Individual timings, response digests, and costs come from the Python benchmark.

## Exit codes

| Code | Outcome |
| --- | --- |
| 0 | Command succeeded |
| 1 | I/O or unclassified failure |
| 2 | Insufficient public technical surface |
| 3 | Generation or verification failed |
| 4 | Invalid configuration or command line readiness |
