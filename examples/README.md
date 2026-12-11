# Live examples

OpenRouter synthesized each Python project from its prospect’s public documentation. Each project made 10 successful requests to the public GitHub REST API for that prospect’s repository. OpenRouter’s reported account usage increased by $0. The benchmark requests were also unbilled.

| Prospect | Public repository | Receipt | Evidence Card |
| --- | --- | --- | --- |
| Resend | `resend/resend-python` | [JSON](resend.com/receipt.json) | [HTML](resend.com/evidence.html) |
| Stripe | `stripe/stripe-python` | [JSON](stripe.com/receipt.json) | [HTML](stripe.com/evidence.html) |
| Supabase | `supabase/supabase` | [JSON](supabase.com/receipt.json) | [HTML](supabase.com/evidence.html) |

Download an HTML file and open it locally to view the Evidence Card offline. Its SHA-256 stamp matches the adjacent `receipt.json`.

Each run used a diagnostic build to inject a Python syntax error into the first valid LLM response. The static verifier rejected the error, and the repaired response passed static and live checks on the second attempt. To rerun a benchmark, set `PUBLIC_REPO_URL` to `https://api.github.com/repos/<owner>/<repo>` for its row and run `poc-forge verify examples/resend.com -b github -n 10` from the repository root, replacing the directory for Stripe or Supabase. The [blueprint](../blueprints/github_public.toml) captures the operation and pricing.
