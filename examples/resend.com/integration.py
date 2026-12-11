import hashlib
import json
import os
import time
import urllib.error
import urllib.request


def fetch_repo_metadata():
    url = os.environ['PUBLIC_REPO_URL']
    req = urllib.request.Request(url, headers={'User-Agent': 'poc-synth/0.1', 'Accept': 'application/vnd.github+json'}, method='GET')
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            body = resp.read()
            status = resp.status
    except urllib.error.HTTPError as exc:
        body = exc.read()
        status = exc.code
    latency_ms = (time.perf_counter() - start) * 1000.0
    return status, body, latency_ms


def validate(body):
    data = json.loads(body.decode('utf-8'))
    for key in ('full_name', 'html_url', 'stargazers_count'):
        if key not in data:
            raise ValueError('missing field: ' + key)
    return data


def digest(body):
    return hashlib.sha256(body).hexdigest()
