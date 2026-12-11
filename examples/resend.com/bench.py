import argparse
import json
import sys

from integration import digest, fetch_repo_metadata, validate


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--trials', type=int, required=True)
    args = parser.parse_args()
    if args.trials < 1:
        print('trials must be >= 1', file=sys.stderr)
        raise SystemExit(2)
    for trial in range(1, args.trials + 1):
        status, body, latency_ms = fetch_repo_metadata()
        if status == 200:
            try:
                validate(body)
            except Exception as exc:
                print(f'validation failed trial {trial}: {exc}', file=sys.stderr)
                raise SystemExit(1) from exc
        record = {
            'track': 'vendor',
            'trial': trial,
            'status': status,
            'latency_ms': float(latency_ms),
            'bytes': len(body),
            'sha256': digest(body),
            'sample_preview': body.decode('utf-8', errors='replace')[:240],
            'cost_usd': 0.0,
        }
        print(json.dumps(record), flush=True)


if __name__ == '__main__':
    main()
