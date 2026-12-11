# Resend GitHub Metadata POC

## Goal
Benchmark the unauthenticated GitHub repository metadata GET specified by `PUBLIC_REPO_URL` (for example a Resend public SDK repository such as `https://github.com/resend/resend-node`). Each trial makes exactly one live `urllib.request` GET with a `User-Agent` header and a 10-second timeout, times the request and body read with `time.perf_counter()`, validates `full_name`, `html_url`, and `stargazers_count`, computes SHA-256 from the raw response bytes at runtime, and prints one JSON object per trial to stdout. GitHub charges zero USD for this unauthenticated read-only request, so `cost_usd` is `0.0`.

## Run
```
PUBLIC_REPO_URL=https://api.github.com/repos/resend/resend-node uv run python bench.py --trials 3
```
Set `PUBLIC_REPO_URL` in the environment; no credentials are sent and no secrets are read from disk.

## Verified Resend endpoint explained
The Resend OpenAPI document at `https://resend.com/openapi.yaml` declares server `https://api.resend.com` with `bearerAuth` security, and documents `GET /audiences` (Retrieve a list of audiences, deprecated in favour of Segments) returning `ListAudiencesResponseSuccess`, and `POST /audiences` returning `201`. The same document defines `ListApiKeysResponse` with `object`, `has_more`, and `data` items referencing `ApiKey` (`id`, `name`, `created_at`, `last_used_at`). This POC does not call those authenticated Resend endpoints; it benchmarks only the public GitHub metadata endpoint named by `PUBLIC_REPO_URL`, joining the prospect public documentation surface with current metadata for its public SDK repository.

## Grounded citations
- Chunk `6767618b015ab5a1f1c7e9aea6f10d600c6f58d2913f74c14afeecef5ef61ddd` sha256 `dc42bbed3a8c4357bc22d0f514fc798634bcacf73cda533cbac8442212936b97` source `https://resend.com/openapi.yaml` - OpenAPI server, bearerAuth, and `POST /emails`.
- Chunk `99edb27c220a4e9b3e3d41f40bea17a9c1132a053395e333e5db04ac64ee564f` sha256 `7951cac45f19429c1516f69431cba8e5a53af2ee82d354b7b7774623b9c71362` source `https://resend.com/openapi.yaml` - `GET /audiences` and `POST /audiences`.
- Chunk `327772fded7e41bc7f8dbb88beebd9a6cf5367ec4e7e7197d49a1fb0cdc051ea` sha256 `a5d81aa5fe8e783770873632e17b4748e1a931e67c9b97f66cc9b34e9fee3bfd` source `https://resend.com/openapi.yaml` - `ListApiKeysResponse` and `ApiKey` schema.
- Chunk `26481f8e58338ccfe8fc0e0c2e605f97ce997da7bb982d2c07c98eb51ebf3d9c` sha256 `5b617964db3982a42c52210f06df3b4d44e616b131dba89f8d7c6fd63702f63d` source `https://resend.com/openapi.json` - audiences paths in OpenAPI JSON.
