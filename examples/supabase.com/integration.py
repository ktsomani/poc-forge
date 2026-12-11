import hashlib
import json
import time
import urllib.request


def fetch_repo_metadata(url):
    request = urllib.request.Request(url, headers={"User-Agent": "poc-synth-benchmark", "Accept": "application/vnd.github+json"}, method="GET")
    start = time.perf_counter()
    with urllib.request.urlopen(request, timeout=10) as response:
        body = response.read()
        status = response.status
    latency_ms = (time.perf_counter() - start) * 1000.0
    data = json.loads(body.decode("utf-8"))
    for field in ("full_name", "html_url", "stargazers_count"):
        if field not in data:
            raise ValueError(f"missing field in repository metadata: {field}")
    digest = hashlib.sha256(body).hexdigest()
    preview = body.decode("utf-8", errors="replace")[:240]
    return status, latency_ms, body, digest, preview
