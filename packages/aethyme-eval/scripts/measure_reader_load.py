"""Run a bounded read-only burst against a frozen diagnostic set. No source text is logged."""

import argparse
import concurrent.futures
import json
import math
import statistics
import subprocess
import threading
import time
from pathlib import Path

from collect_retrieval import PersistentRequest


def worker(binary, repo, revision, queue, barrier):
    samples = []
    with PersistentRequest(binary, repo) as request:
        caps = request({"schema_version": 1, "operation": "capabilities"})
        if caps["revision"] != revision:
            raise ValueError("unexpected revision")
        barrier.wait(timeout=25)
        while True:
            job = queue.get()
            if job is None:
                break
            start, payload, expected = job
            admitted = time.perf_counter()
            result = request(payload)
            ended = time.perf_counter()
            if (
                result["status"] != expected["status"]
                or result["result"]["citations"] != expected["citations"]
            ):
                raise ValueError("reader disagrees with frozen reference")
            samples.append(
                ((admitted - start) * 1000, (ended - admitted) * 1000, (ended - start) * 1000)
            )
    return samples


def measure(binary, repo, manifest, reference, clients, rounds, workers):
    import hashlib
    import queue

    if not (1 <= workers <= 4 and workers <= clients <= 256 and 1 <= rounds <= 100):
        raise ValueError("invalid load bounds")
    raw = json.dumps(manifest, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    if reference["manifest_sha256"] != hashlib.sha256(raw).hexdigest():
        raise ValueError("wrong manifest")
    with binary.open("rb") as stream:
        if reference["binary_sha256"] != hashlib.file_digest(stream, "sha256").hexdigest():
            raise ValueError("wrong executable")
    tasks = manifest["tasks"]
    if not tasks or any(set(t) != {"id", "question"} for t in tasks):
        raise ValueError("expected an unlabeled diagnostic manifest")
    revision = manifest["revision"]
    jobs = queue.SimpleQueue()
    barrier = threading.Barrier(workers + 1)
    if (
        subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=repo, text=True, timeout=10
        ).strip()
        != manifest["git_head"]
    ):
        raise ValueError("wrong repository checkout")
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futures = [
            pool.submit(worker, binary, repo, revision, jobs, barrier) for _ in range(workers)
        ]
        try:
            barrier.wait(timeout=25)
            start = time.perf_counter()
            for i in range(clients * rounds):
                t = tasks[i % len(tasks)]
                jobs.put(
                    (
                        time.perf_counter(),
                        {
                            "schema_version": 1,
                            "operation": "search",
                            "revision": revision,
                            "request": t["question"],
                            "limit": 10,
                        },
                        reference["results"][t["id"]],
                    )
                )
        finally:
            for _ in futures:
                jobs.put(None)
        samples = [row for f in futures for row in f.result()]
    if len(samples) != clients * rounds:
        raise ValueError("missing responses")
    elapsed = time.perf_counter() - start
    return {
        "schema": "reader-burst/v1",
        "workers": workers,
        "queued": len(samples),
        "seconds_including_shutdown": elapsed,
        "requests_per_second": len(samples) / elapsed,
        "latency_ms": {
            name: {
                "median": statistics.median(v),
                "p95": sorted(v)[math.ceil(len(v) * 0.95) - 1] if len(v) >= 30 else None,
            }
            for name, v in zip(
                ("queue", "service", "total"), zip(*samples, strict=True), strict=True
            )
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("manifest", "reference", "binary", "repo"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--clients", type=int, default=100)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--workers", type=int, default=2)
    a = parser.parse_args()
    print(
        json.dumps(
            measure(
                a.binary.resolve(),
                a.repo.resolve(),
                json.loads(a.manifest.read_bytes()),
                json.loads(a.reference.read_bytes()),
                a.clients,
                a.rounds,
                a.workers,
            )
        )
    )


if __name__ == "__main__":
    main()
