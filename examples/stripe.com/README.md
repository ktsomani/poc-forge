# GitHub Public SDK Metadata POC

## Goal

Benchmark one unauthenticated, read-only GitHub repository metadata GET per trial. The endpoint URL is read strictly from `PUBLIC_REPO_URL` in the environment. Each request uses `urllib.request`, a `User-Agent` header, and a 10-second timeout. The raw JSON response is checked for `full_name`, `html_url`, and `stargazers_count`. GitHub charges zero USD for this unauthenticated read-only request, so `cost_usd` is `0.0`.

Run:

```bash
PUBLIC_REPO_URL=<github-repository-metadata-url> uv run python bench.py --trials 3
```

Each trial prints one JSON object per line to stdout with track, trial, status, latency_ms, bytes, sha256 of the raw body, sample_preview, and cost_usd. Errors go to stderr.

## Verified endpoint / schema

The benchmarked schema is the GitHub repository metadata JSON object returned by the URL supplied via `PUBLIC_REPO_URL`, validated at runtime for `full_name`, `html_url`, and `stargazers_count`.

Prospect documentation context is grounded in the Stripe documentation index at https://docs.stripe.com/llms.txt and https://stripe.com/llms.txt . The index describes Stripe documentation including API references and integration guides; this POC does not send any credentials to prospect endpoints and does not call prospect endpoints.

## Grounded chunk citations

- Chunk `c9302a0f292e3fc41c57878887a2385d685af68cc3887a1f20fb2611ef00c57c` sha256 `5e26e8689cc31b3ae020407dd0acc2f394efd3a3dece5dba21019baab3737ce7` source https://docs.stripe.com/llms.txt
- Chunk `d40d71aeb2a8d033600bf5c7d1792b59ddd6dfc390844222480630f8a404587a` sha256 `46dd729d47ef94c975208ee6c104f8477f1ac4b36b48da5a345217fdef2b0a16` source https://docs.stripe.com/llms.txt
- Chunk `a54649cf6762be7d66e62da8682157ec55d78f83b14117b36102bf6ca2ef3afb` sha256 `30bdf35d7a23b31a7a7e8c98c96a547b2022ede012b1b80f6febc058b404482c` source https://docs.stripe.com/llms.txt
- Chunk `b51a9df1ae8802236f2e2da513a96a821168a98ded56db6bb6ec` sha256 `506158f2b23dc702cefc3181b70dd02d08a4eda4d1bca8f43e09f36fda7ba900` source https://docs.stripe.com/llms.txt
- Chunk `21a04899008397f86790cc1bc747ad53b1cc4eba92a76ecdcf3cffb351c19183` sha256 `7b75cd15ea8af927aba4dd354eb766d16c2d8664b912d5bd54fcb1e5cfbca49d` source https://docs.stripe.com/llms.txt
- Chunk `cfca8879ee7a71025214a61e7485e42ebce72f70d03c3c29d42f848c6c5c889b` sha256 `8241cd3f43d5d79dbb6c4752c6150ac64d0f013ae04733d4ea47cedb39091837` source https://docs.stripe.com/llms.txt
- Chunk `154f7dd95f01ff9231fd29e53c17bc1293bedcb280cd8b7cee37a298636d8d5a` sha256 `963e48b0dde49ce84b403bdf75eade7d6a6c5e22963dbfa2dff5833ddb58871e` source https://docs.stripe.com/llms.txt
- Chunk `704a139b72043b90192c0ad96eeb7b3c5fa8faae8cd9f5e3fe2b3899e4e4031a` sha256 `cf1d29e584443b2322473e6d50dcc6991010ef548a1cf17214d0633c6efb783e` source https://stripe.com/llms.txt
