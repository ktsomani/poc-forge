# poc-forge

[![Rust checks](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml)

**Code-first presales GTM engine in Rust.** Point `poc-forge` at a prospect's public technical docs and a vendor TOML blueprint—get a runnable Python integration PoC, live benchmark receipts, a standalone HTML Evidence Card, and a ready-to-send `AE_BRIEF.md` in under a minute.

Built for the moment in a B2B technical deal when a buyer asks *"Will this work with our stack?"*—replacing fake clickable HTML tours and two-week Solutions Engineering wait times with verified code.

**[Browse live verified examples](examples/README.md)** — Resend, Stripe, and Supabase (30 live API trials, $0 synthesis via OpenRouter free router).

---

## What It Generates

Every verified `forge` run publishes a clean, self-contained output directory:

| Artifact | Purpose |
| :--- | :--- |
| **`AE_BRIEF.md`** | Crisp technical follow-up brief an Account Executive can drop directly into an email or Slack thread. |
| **`evidence.html`** | Standalone, zero-dependency HTML Evidence Card with latency percentiles, inline SVG chart, grounded doc citations, and SHA-256 stamp. |
| **`receipt.json`** | Per-track nearest-rank percentiles, success rate, reported costs, output/source digests, and raw response digests. |
| **Python PoC project** | Runnable, isolated `uv` project (`integration.py`, `bench.py`, `pyproject.toml`) grounded in the prospect's real docs—never mocked. |

## How It Works

1. **Probe & Local Index (Zero Scraping API Cost):** Crawls verified technical paths (`llms.txt`, OpenAPI specs, technical sitemaps, GitHub orgs) and builds a persistent local Tantivy BM25 index (`.poc-index/`). **Hard-aborts with exit code `2`** on marketing-only sites so reps never send fabricated AI slop.
2. **Grounded Synthesis:** Queries the local index for real auth headers, schemas, and endpoints, generates the Python PoC, and auto-repairs syntax or audit failures.
3. **Anti-Mock & Live Verification:** Runs static anti-mock audits, executes live trials in a temporary `uv` environment with allowlisted env vars, checks independent subprocess wall-clock physics, and scans for leaked secrets before publishing.
4. **Publish & Re-Verify:** Emits `evidence.html`, `AE_BRIEF.md`, and `receipt.json`. Anyone can rerun `poc-forge verify` later to check blueprint/file digests and live benchmark health.

---

## Install

Requires **Rust (edition 2024)**. For live verification, install **`uv`** and **Python 3.11+**.
CI verifies the default build and test suite across Windows MSVC, Linux, and macOS (`reqwest` uses `native-tls`; Linux builds require the distro's OpenSSL dev package and `pkg-config`).

```shell
cargo install --locked --path crates/poc-cli
poc-forge doctor --vendor blueprints/llm_gateway.toml
```

---

## Quickstart

### 1. Probe, Search & Dry-Run ($0, No Synthesis Key Needed)
Supply any public DNS domain (add `--github <org>` for a known GitHub organization; optional `GITHUB_TOKEN` raises GitHub API rate limits):

```shell
poc-forge probe resend.com --cache-dir .cache/resend --out surface.json
poc-forge search --index .cache/resend --query "authentication API key" --top-k 5 --json
poc-forge forge --prospect resend.com --vendor blueprints/llm_gateway.toml --cache-dir .cache/resend --dry-run
```

The cache stores `surface.json`, `.poc-index/chunks.jsonl`, and Tantivy segments. Pass `--fresh` to refresh public sources. Dry runs estimate benchmark charges when the blueprint defines per-request costs for every track.

*Optional neural reranking:* Enable the `poc-index/neural` Cargo feature to download `fastembed` model assets and apply Reciprocal Rank Fusion (RRF) over the top 25 BM25 candidates.

### 2. Forge a Live Verified PoC ($0 with OpenRouter Free Router)
On Windows, `--openrouter` uses the OpenRouter free-model router. The first live run prompts for a masked key, validates it against OpenRouter, and stores it under `poc-forge.openrouter` in Windows Credential Manager for reuse:

```powershell
$env:PUBLIC_REPO_URL = "[https://api.github.com/repos/resend/resend-python](https://api.github.com/repos/resend/resend-python)"
poc-forge forge --openrouter --prospect resend.com --vendor blueprints/github_public.toml --trials 10 --out forge-out
```

* Check key readiness: `poc-forge doctor --openrouter`
* Rotate stored Windows key: add `--replace-openrouter-key` to a live `forge --openrouter` run.
* Non-Windows / CI automation: set `OPENROUTER_API_KEY` (overrides stored keys on ordinary runs).

### 3. Forge & Re-Verify with Any Vendor Blueprint
Configure the required env vars declared by your blueprint (for `blueprints/llm_gateway.toml`, set `OPENAI_BASE_URL` and `OPENAI_API_KEY` and confirm model + billing tariff in the TOML):

```shell
poc-forge forge --prospect resend.com --vendor blueprints/llm_gateway.toml --trials 20 --out forge-out
poc-forge verify --dir forge-out --vendor blueprints/llm_gateway.toml --trials 10
```

Open `forge-out/evidence.html` in a browser or read `forge-out/AE_BRIEF.md`. Compare `receipt.json`'s SHA-256 digest against the Evidence Card stamp to check receipt integrity. Running `verify` checks blueprint and project file digests first when a receipt is present, then reruns static and live checks.

---

## Configuration Reference

| Environment Variable | Purpose |
| :--- | :--- |
| `GITHUB_TOKEN` | Optional. Raises GitHub REST API rate limits during `probe`. |
| `OPENROUTER_API_KEY` | OpenRouter key for `--openrouter` on Linux/macOS/CI (takes precedence over Windows Credential Manager). |
| `POC_SYNTH_PROVIDER` | Synthesis provider (`openai` default, or `anthropic`). |
| `POC_SYNTH_API_KEY` | Dedicated synthesis credential (falls back to the selected provider's key if unset). |
| `POC_SYNTH_BASE_URL` | Custom OpenAI-compatible synthesis base URL. |
| `POC_SYNTH_MODEL` | Override default synthesis model identifier. |
| `POC_SYNTH_JSON_MODE` | Set to `1` to request provider-side JSON object mode on compatible models. |
| `POC_SYNTH_TIMEOUT_SECS` | Synthesis HTTP timeout in seconds (default `90`, max `300`). |

---

## Verification Model & Security Boundaries

* **Execution boundary:** Generated Python executes with the current user's OS permissions inside a temporary project directory using an allowlisted environment and a separate `uv` environment. Always use scoped benchmark credentials and trusted blueprints.
* **What the verifier proves independently:** The static audit rejects known mocking and fabrication patterns. During live execution, the Rust verifier measures total subprocess wall time independently and rejects impossible aggregate timing, constant latency across five or more trials, malformed digests, and leaked secrets.
* **Trust scope:** Individual per-trial timings, response digests, and reported costs are emitted by the generated Python benchmark. The Evidence Card SHA-256 stamp is an unkeyed content digest over `receipt.json`.

---

## Exit Codes

| Code | Outcome |
| :--- | :--- |
| `0` | Command succeeded |
| `1` | I/O or unclassified failure |
| `2` | Insufficient public technical surface (hard abort) |
| `3` | Generation or verification failed |
| `4` | Invalid configuration or CLI readiness |
