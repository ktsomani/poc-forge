import argparse
import json
import os
import sys

from integration import run_trial


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--trials", type=int, required=True)
    args = parser.parse_args()
    if args.trials < 1:
        parser.error("--trials must be positive")
    for track, config in TRACKS.items():
        try:
            for number in range(1, args.trials + 1):
                result = run_trial(track, number, ENDPOINTS[track], config,
                                   os.environ[config["api_key_env"]], PROMPT)
                print(json.dumps(result, allow_nan=False), flush=True)
        except (OSError, KeyError, ValueError):
            print(f"{track}: benchmark failed while reading credentials or making a live request",
                  file=sys.stderr)
            return 1
    return 0
