# poc-forge

[![Rust checks](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/ktsomani/poc-forge/actions/workflows/ci.yml)

**A CLI for sales engineers building prospect-specific proofs of concept.**

When a buyer asks “Will this work with our stack?”, give them a runnable Python project and evidence they can inspect. poc-forge indexes public technical docs, builds a PoC from a vendor blueprint, and runs a live benchmark. Passing runs produce an offline Evidence Card, a hashed receipt, and a brief for the account team.

## See a real run

These published examples made ten live, unbilled GitHub repository metadata requests each. Their Python projects were synthesized from the prospect's docs with OpenRouter's free tier. [Example run details](examples/README.md)

| Prospect | Successful trials | Evidence Card | Receipt |
| --- | --- | --- | --- |
| Resend | 10 of 10 | [HTML](examples/resend.com/evidence.html) | [JSON](examples/resend.com/receipt.json) |
| Stripe | 10 of 10 | [HTML](examples/stripe.com/evidence.html) | [JSON](examples/stripe.com/receipt.json) |
| Supabase | 10 of 10 | [HTML](examples/supabase.com/evidence.html) | [JSON](examples/supabase.com/receipt.json) |

Download an Evidence Card and open it locally to see the chart, citations, and receipt hash.

## Quickstart

From a checkout, install with Rust stable. Live benchmarking uses Python 3.11+ and uv. Linux builds use system OpenSSL development headers and pkg-config.

```shell
cargo install --locked --path crates/poc-cli
poc-forge run resend.com --dry-run
```

Dry runs show what the crawler found and which sources the benchmark would use. On Windows, run a local executable using `.\poc-forge.exe` from its folder, or call it by its full path.

For a head-to-head evaluation, configure `GROQ_API_KEY` and `GEMINI_API_KEY` in your terminal. Use keys on the providers' free tiers for a free-tier run. The blueprint's USD figures estimate production cost from configured tariffs and measured tokens. Actual billing depends on your accounts and quotas.

```shell
poc-forge doctor
poc-forge run resend.com --open
poc-forge verify poc-resend-com
```

The default showdown runs the same extraction prompt against Groq GPT-OSS 20B and Gemini 3.8 Flash, eight trials per model. It checks the required keys in each JSON response. Structured blueprints generate the benchmark driver locally. The provider calls are the live benchmark itself.

## Use your own API or SDK

Short blueprint names are `showdown`, `gateway`, and `github`. Use `-b` with a file path to supply your own. The [blueprint template](blueprints/vendor_template.toml) shows the legacy vendor API format. The [showdown blueprint](blueprints/inference_showdown.toml) shows per-track model, credential, tariff, and JSON key settings.

A legacy blueprint uses a synthesis provider to write the integration. For the public GitHub benchmark on Windows:

```powershell
$env:PUBLIC_REPO_URL = "https://api.github.com/repos/resend/resend-python"
poc-forge run resend.com -b github --openrouter -n 5 -o resend-github
```

Windows prompts for an OpenRouter key if needed and stores it in Credential Manager after validation. Set `OPENROUTER_API_KEY` for automation or another OS. Add `--replace-openrouter-key` to replace a saved key. For other synthesis providers, set `POC_SYNTH_PROVIDER` alongside a provider key, or allow the CLI to detect it. `POC_SYNTH_MODEL`, `POC_SYNTH_BASE_URL`, `POC_SYNTH_JSON_MODE`, and `POC_SYNTH_TIMEOUT_SECS` control synthesis settings.

## What a passing run gives you

| Artifact | What to review |
| --- | --- |
| `integration.py` and `bench.py` | Runnable integration and benchmark |
| `evidence.html` | Side-by-side metrics, latency chart, source citations, and response samples |
| `receipt.json` | Trial records, timing and schema metrics, token estimates, and source and file hashes |
| `AE_BRIEF.md` | Copy-ready follow-up, discovered technical surface, and a verification command |
| `blueprint.toml` | The exact blueprint used by `verify` |

The Rust verifier rejects known mock patterns, checks an independently measured wall clock against sequential trial times, rejects constant latencies across five or more trials, and scans for secrets before publishing. The benchmark reports per-trial timings and response hashes. Generated Python runs with your user permissions in a separate uv environment with an allowlisted environment. Review the generated code before using broader credentials.

## Command reference

| Command | Use |
| --- | --- |
| `poc-forge run <domain> [-b <blueprint>] [-n <trials>] [-o <dir>]` | Build and verify a PoC |
| `poc-forge verify <dir> [-b <blueprint>]` | Rerun the benchmark with its bundled blueprint |
| `poc-forge probe <domain> [--out <file>]` | Index public technical docs and show what was found |
| `poc-forge search <domain-or-dir> <query> [-k <count>] [--json]` | Search the local index |
| `poc-forge doctor [blueprint]` | Check the toolchain and credentials |

The cache defaults to `.poc-forge/cache/<sanitized-domain>`. Use `--fresh` to refresh discovery, `--cache-dir` to change the location, and `--github` to specify an organization. Exit code `2` means insufficient public technical surface. Legacy command names and flags still work. The build is checked on Windows MSVC, Ubuntu, and macOS.

[MIT license](LICENSE)
