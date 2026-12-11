import argparse
import json
import os
import sys

from integration import fetch_repo_metadata


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--trials", type=int, required=True)
    args = parser.parse_args()
    url = os.environ["PUBLIC_REPO_URL"]
    for trial in range(1, args.trials + 1):
        try:
            status, latency_ms, body, digest, preview = fetch_repo_metadata(url)
        except Exception as exc:
            print(f"trial {trial} failed: {exc}", file=sys.stderr)
            raise SystemExit(1) from exc
        record = {"track": "vendor", "trial": trial, "status": status, "latency_ms": float(latency_ms), "bytes": len(body), "sha256": digest, "sample_preview": preview, "cost_usd": 0.0}
        print(json.dumps(record), flush=True)


if __name__ == "__main__":
    main()
