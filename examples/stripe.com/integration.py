import hashlib
import json
import time
import urllib.error
import urllib.request


def fetch_repo(url):
    request = urllib.request.Request(
        url,
        headers={"User-Agent": "poc-synth/1.0", "Accept": "application/vnd.github+json"},
        method="GET",
    )
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            body = response.read()
            status = response.status
    except urllib.error.HTTPError as exc:
        body = exc.read()
        status = exc.code
    latency_ms = (time.perf_counter() - start) * 1000.0
    return {
        "status": int(status),
        "body": body,
        "latency_ms": float(latency_ms),
        "sha256": hashlib.sha256(body).hexdigest(),
    }


def validate_repo(body):
    data = json.loads(body.decode("utf-8"))
    for field in ("full_name", "html_url", "stargazers_count"):
        if field not in data:
            raise ValueError(f"missing field: {field}")
    return data
