# Live Verified Examples

Three end-to-end `poc-forge` runs generated via the OpenRouter free-model router (`$0` synthesis spend), statically audited against mocks, scanned for leaked credentials, and verified across **30 live GitHub API trials** (`blueprints/github_public.toml`).

> **Viewing `evidence.html`:** GitHub displays HTML files as source code. Clone the repo and open any `evidence.html` locally in a browser to inspect the dark-mode Evidence Card, inline SVG latency chart, grounded doc citations, and SHA-256 stamp.

---

## Showcase

| Prospect | Blueprint | Live Trials | p50 / p95 | Receipt Stamp | Artifacts |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **Resend** (`resend.com`) | `github_public.toml` | 10 / 10 | `<p50>ms / <p95>ms` | `` `<first-12-hex>` `` | [AE Brief](resend.com/AE_BRIEF.md) · [Evidence Card](resend.com/evidence.html) · [Receipt](resend.com/receipt.json) · [Bench](resend.com/bench.py) |
| **Stripe** (`stripe.com`) | `github_public.toml` | 10 / 10 | `<p50>ms / <p95>ms` | `` `<first-12-hex>` `` | [AE Brief](stripe.com/AE_BRIEF.md) · [Evidence Card](stripe.com/evidence.html) · [Receipt](stripe.com/receipt.json) · [Bench](stripe.com/bench.py) |
| **Supabase** (`supabase.com`) | `github_public.toml` | 10 / 10 | `<p50>ms / <p95>ms` | `` `<first-12-hex>` `` | [AE Brief](supabase.com/AE_BRIEF.md) · [Evidence Card](supabase.com/evidence.html) · [Receipt](supabase.com/receipt.json) · [Bench](supabase.com/bench.py) |

*Note: Each run crawled and indexed the prospect's public technical docs locally in Tantivy (e.g., 234 chunks and 8 grounded citations for Resend) before synthesizing the Python integration.*

---

## Open an Evidence Card Locally

```powershell
# Windows (PowerShell)
start .\examples\resend.com\evidence.html

shell
# macOS / Linux
open examples/[resend.com/evidence.html](https://resend.com/evidence.html)      # macOS
xdg-open examples/[resend.com/evidence.html](https://resend.com/evidence.html)  # Linux



## Independently Re-Verify Any Example

Verify blueprint/file digests, re-run the static anti-mock audit, and execute fresh live trials in an isolated `uv` environment:

powershell
# PowerShell (Resend example)
$env:PUBLIC_REPO_URL = "[https://api.github.com/repos/resend/resend-python](https://api.github.com/repos/resend/resend-python)"
poc-forge verify --dir examples/resend.com --vendor blueprints/github_public.toml --trials 10


shell
# macOS / Linux (Resend example)
PUBLIC_REPO_URL="[https://api.github.com/repos/resend/resend-python](https://api.github.com/repos/resend/resend-python)" \
  poc-forge verify --dir examples/resend.com --vendor blueprints/github_public.toml --trials 10


To verify that `evidence.html` matches its committed `receipt.json`, compare the file's SHA-256 digest against the stamp printed in the Evidence Card header:

powershell
# Windows
Get-FileHash .\examples\resend.com\receipt.json -Algorithm SHA256

shell
# macOS / Linux
shasum -a 256 examples/[resend.com/receipt.json](https://resend.com/receipt.json)


---

## What Each Example Folder Contains

* **`AE_BRIEF.md`** — Copy-paste technical follow-up summary for an Account Executive.
* **`evidence.html`** — Standalone dark-mode HTML Evidence Card with inline SVG chart and source citations.
* **`receipt.json`** — Nearest-rank latency percentiles, success rate, source/file digests, and raw response hashes.
* **`integration.py` / `bench.py` / `pyproject.toml`** — Runnable, anti-mocked Python PoC (`uv run --project examples/<domain> python bench.py --trials 5`).
