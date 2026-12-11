# Proof of Concept

## Goal
Benchmark the unauthenticated GitHub public repository metadata GET specified by `PUBLIC_REPO_URL`, joining the prospect Supabase public documentation surface with current metadata for its public SDK/platform repository. Each trial makes exactly one live `urllib.request` GET with a `User-Agent` header and a 10-second timeout, times the request and body read with `time.perf_counter()`, parses the raw JSON, verifies `full_name`, `html_url`, and `stargazers_count`, computes SHA-256 from the raw bytes at runtime, and prints one JSON object per trial to stdout. GitHub charges zero USD for this unauthenticated read-only request, so `cost_usd` is `0.0`.

## Verified prospect endpoint
The Supabase Management API OpenAPI spec declares server `https://api.supabase.com` and `GET /v1/projects` (operation `v1-list-all-projects`, summary "List all projects"), secured by the `bearer` HTTP scheme, returning an array of `V1ProjectWithDatabaseResponse_Output`. This PoC does not call that authenticated endpoint; it explains it as the verified prospect surface and benchmarks only the unauthenticated GitHub metadata endpoint from `PUBLIC_REPO_URL`.

## Grounded citations
- Chunk ID: 5aa100c02ee7cf68356c03f5e390ae3a26296b59659ebba0cb941923b175081c
- Chunk SHA-256: a0451cbebfbc404d492707b1dd5ec4bf46f86cffba9820d94d47148dff279063
- Source URL: https://supabase.com/openapi.json
- Chunk ID: a7c3a751ac6004b245d6669c9d3744332451dfcc2940bf09880b77c14e413b3e
- Chunk SHA-256: 214d6b84191788d6056ff49150cc6de137cd066c6a98a75abe235ad9beb5a573
- Source URL: https://supabase.com/llms.txt
- Chunk ID: 6e366ec486d709b722a857761719246f23233ceccf29e5a74f88ea5799e9f4d0
- Chunk SHA-256: d3fd7fa1acc3f002cec49e8233b68518e441319a558e05370a4ba350f93c6ec7
- Source URL: https://supabase.com/llms.txt

## Run
Set `PUBLIC_REPO_URL` to the live GitHub repository metadata URL, then run `python bench.py --trials 3`.
