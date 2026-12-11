# Technical brief

- stripe.com benchmarked with GitHub public SDK metadata API.
- 8 indexed technical sources grounded the integration.
- Vendor p50 205.36 ms, p95 707.36 ms, p99 707.36 ms, and 100.0% HTTP success.
- Vendor cost was $0.0000 per 1,000 requests.
- Receipt records response digests for 10 live requests.

Reproduce with `uv run bench.py --trials 5`.
