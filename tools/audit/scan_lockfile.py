#!/usr/bin/env python3
"""将 Cargo.lock 中公开 crates.io 包的精确版本提交给 OSV 查询。"""

from concurrent.futures import ThreadPoolExecutor
import datetime
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib

LOCKFILE = Path(__file__).resolve().parents[2] / "Cargo.lock"
API = "https://api.osv.dev/v1/querybatch"


def query(batch):
    body = {"queries": [{"package": {"ecosystem": "crates.io", "name": name}, "version": version}
                        for name, version in batch]}
    response = subprocess.run([
        "curl", "-fsS", "--retry", "3", "--retry-all-errors", "--max-time", "12",
        "--connect-timeout", "5", "-H", "Content-Type: application/json", "--data-binary", "@-", API,
    ], input=json.dumps(body), text=True, capture_output=True, timeout=65)
    if response.returncode:
        return [], [f"{name}@{version}" for name, version in batch]
    matches = []
    for (name, version), result in zip(batch, json.loads(response.stdout)["results"], strict=True):
        if result.get("vulns"):
            matches.append({"name": name, "version": version, "advisories": result["vulns"]})
    return matches, []


def scan():
    raw = LOCKFILE.read_bytes()
    packages = tomllib.loads(raw.decode())["package"]
    public = sorted((package["name"], package["version"]) for package in packages
                    if package.get("source") == "registry+https://github.com/rust-lang/crates.io-index")
    batches = [public[start:start + 30] for start in range(0, len(public), 30)]
    matches, unknown = [], []
    with ThreadPoolExecutor(max_workers=4) as pool:
        for batch_matches, batch_unknown in pool.map(query, batches):
            matches.extend(batch_matches)
            unknown.extend(batch_unknown)
    return {
        "queried_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "lockfile_sha256": hashlib.sha256(raw).hexdigest(),
        "lockfile_packages": len(packages),
        "queried_public_registry_packages": len(public) - len(unknown),
        "unqueried_public_registry_packages": unknown,
        "matches": matches,
    }


if __name__ == "__main__":
    report = scan()
    json.dump(report, sys.stdout, ensure_ascii=False, indent=2)
    print()
    raise SystemExit(int(bool(report["unqueried_public_registry_packages"])))
