import argparse
import json
import os
import sys

from integration import fetch_repo, validate_repo


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--trials", type=int, required=True)
    args = parser.parse_args()
    if args.trials < 1:
        print("--trials must be >= 1", file=sys.stderr)
        return 2
    try:
        url = os.environ["PUBLIC_REPO_URL"]
    except KeyError:
        print("PUBLIC_REPO_URL is not set", file=sys.stderr)
        return 2
    for trial in range(1, args.trials + 1):
        try:
            result = fetch_repo(url)
            if result["status"] == 200:
                validate_repo(result["body"])
        except Exception as exc:
            print(f"trial {trial} failed: {exc}", file=sys.stderr)
            return 1
        body = result["body"]
        record = {
            "track": "vendor",
            "trial": trial,
            "status": result["status"],
            "latency_ms": float(result["latency_ms"]),
            "bytes": len(body),
            "sha256": result["sha256"],
            "sample_preview": body.decode("utf-8", errors="replace")[:240],
            "cost_usd": 0.0,
        }
        print(json.dumps(record), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
