# poc-forge

[![Rust checks](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml)

**A CLI for sales engineers building prospect-specific proofs of concept.**

When a buyer asks “Will this work with our stack?”, give them a Python project they can run and evidence they can inspect.

Give poc-forge a prospect’s public domain and a TOML blueprint for the API you want to demonstrate. It finds and indexes technical docs, generates a Python project grounded in those docs, and runs the project against a live endpoint. A passing run produces a runnable project, a benchmark receipt, and a standalone Evidence Card stamped with the receipt’s SHA-256 hash.

## See a real run

The examples below use each prospect’s public docs to generate a PoC. Each benchmark made ten live requests to the **GitHub repository metadata API** for that prospect’s project. OpenRouter synthesized the projects and reported $0 in usage. The benchmark requests were also unbilled.

| Prospect | Successful trials | Evidence Card | Receipt |
| --- | --- | --- | --- |
| Resend | 10 of 10 | [Download HTML](examples/resend.com/evidence.html) | [JSON](examples/resend.com/receipt.json) |
| Stripe | 10 of 10 | [Download HTML](examples/stripe.com/evidence.html) | [JSON](examples/stripe.com/receipt.json) |
| Supabase | 10 of 10 | [Download HTML](examples/supabase.com/evidence.html) | [JSON](examples/supabase.com/receipt.json) |

Download a card and open it in a browser. It works offline and includes the latency chart, linked source citations, and receipt hash. Each example recovered on its second synthesis attempt after a deliberately injected Python syntax error. [Example run details](examples/README.md)

## Start with a dry run

From a checkout of this repository, install the CLI with Rust stable. A dry run crawls and searches public docs locally and shows excerpts from the indexed chunks selected for synthesis. It skips both synthesis and live benchmark calls.

```shell
cargo install --locked --path crates/poc-cli
poc-forge forge --prospect resend.com --vendor blueprints/github_public.toml --dry-run
```

**PowerShell with a local executable.** Run this from the folder containing `poc-forge.exe`. From another folder, replace `.\poc-forge.exe` with `& 'C:\path\to\poc-forge.exe'`.

```powershell
.\poc-forge.exe probe resend.com --out resend-surface.json
```

The default build is checked on Windows MSVC, Ubuntu, and macOS. Linux builds use the system OpenSSL development libraries and `pkg-config` through native TLS. Live runs also need `uv` and Python 3.11 or newer.

## Run a live demo

From the repository root in PowerShell, try the public GitHub benchmark. OpenRouter handles synthesis and the generated Python measures a live, read-only GitHub API call.

```powershell
$env:PUBLIC_REPO_URL = "https://api.github.com/repos/resend/resend-python"
poc-forge forge --openrouter --prospect resend.com --vendor blueprints/github_public.toml --trials 10 --out resend-demo
```

On Windows, the first live `--openrouter` run prompts for a masked key and validates it before saving it as `poc-forge.openrouter` in Windows Credential Manager. Later runs reuse it. Use `poc-forge doctor --openrouter` to check key availability or add `--replace-openrouter-key` to replace it. On other platforms and in automation, supply `OPENROUTER_API_KEY`. The environment variable takes precedence over the saved key in ordinary runs.

Choose a new output directory. After verification passes, it contains these artifacts.

| Artifact | What to review |
| --- | --- |
| `integration.py`, `bench.py`, `pyproject.toml` | The runnable integration and benchmark |
| `evidence.html` | The latency chart, cited sources, and receipt hash |
| `receipt.json` | Trial data, summary metrics, and file and source hashes |
| `AE_BRIEF.md` | A technical summary for the account team |

## Use your own API or SDK

Start with the [vendor blueprint template](blueprints/vendor_template.toml). Declare the read-only operation, allowed SDK imports, exact credential variables, and pricing rule. Add a baseline if you want a side-by-side comparison. The [OpenAI-compatible gateway blueprint](blueprints/llm_gateway.toml) shows how to benchmark structured extraction from public technical docs.

Synthesis and benchmarking can use separate providers and credentials. `--openrouter` selects OpenRouter’s free-model router by default. For other synthesis providers, set `POC_SYNTH_PROVIDER` to `openai` or `anthropic` and configure `POC_SYNTH_API_KEY`, `POC_SYNTH_BASE_URL`, or `POC_SYNTH_MODEL` as needed. The provider’s standard key is the fallback. Set `POC_SYNTH_JSON_MODE=1` for an OpenAI-compatible model that supports JSON mode. The synthesis timeout is 90 seconds by default and 240 seconds with `--openrouter`. Use `POC_SYNTH_TIMEOUT_SECS` to set a timeout up to 300 seconds.

## What verification checks

- **Grounding.** The crawler follows public technical paths and respects robots.txt. A run stops when it cannot establish enough technical surface. Tantivy ranks the indexed chunks, and the receipt records the URLs and hashes used for synthesis.
- **Static audit.** The verifier checks Python source for known mock imports, dummy hosts, synthetic timing patterns, and literal response digests. Synthesis gets up to three attempts to produce a project that passes.
- **Live checks.** The runner uses a separate uv environment and passes only allowlisted variables. It checks trial counts, success rate, timing variance, aggregate timing against independently measured wall time, response-digest format, and secret leaks. Python reports the per-request timings, digests, and costs.
- **Receipt integrity.** Compare the card’s SHA-256 stamp with the hash of `receipt.json`. The receipt also records the project files’ hashes. Rerunning verification checks those hashes before the benchmark when a receipt exists.

Generated Python runs with your OS permissions. Review the blueprint and generated code before reusing the project with broader credentials.

<details>
<summary>CLI reference and cache</summary>

| Command | Use |
| --- | --- |
| `poc-forge doctor --openrouter` | Check Python, uv, the cache, and OpenRouter key availability |
| `poc-forge probe resend.com --cache-dir .cache/resend --out surface.json` | Discover technical sources and write the surface summary |
| `poc-forge search --index .cache/resend --query "authentication API key" --json` | Search the cached documentation |
| `poc-forge forge --prospect resend.com --vendor blueprints/github_public.toml --dry-run` | Inspect grounding and estimated benchmark cost |
| `poc-forge verify --dir resend-demo --vendor blueprints/github_public.toml --trials 10` | Rerun the checks with the benchmark environment configured |

Supply `--github` for a known GitHub organization, `GITHUB_TOKEN` for higher discovery rate limits, or `--fresh` to refresh discovery. The cache contains `surface.json`, the Tantivy index, and `.poc-index/chunks.jsonl`. The optional `poc-index/neural` feature adds local embedding reranking to the top 25 BM25 hits.

Exit codes are `0` for success, `1` for I/O or unclassified errors, `2` for insufficient technical surface, `3` for synthesis or verification failure, and `4` for configuration errors.

</details>

[MIT license](LICENSE)
