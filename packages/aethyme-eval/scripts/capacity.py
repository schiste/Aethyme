"""Run a bounded open-loop simulation of persistent read-only knowledge readers."""

import argparse
import concurrent.futures
import hashlib
import json
import math
import queue
import subprocess
import threading
import time
from contextlib import ExitStack
from pathlib import Path

if __package__:
    from .capacity_resources import Resources
    from .capacity_summary import summarize
    from .collect_retrieval import PersistentRequest
else:
    from capacity_resources import Resources
    from capacity_summary import summarize
    from collect_retrieval import PersistentRequest


def validate(binary, repo, manifest, reference):
    raw = json.dumps(manifest, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    if reference["manifest_sha256"] != hashlib.sha256(raw).hexdigest():
        raise ValueError("wrong manifest")
    with binary.open("rb") as stream:
        if reference["binary_sha256"] != hashlib.file_digest(stream, "sha256").hexdigest():
            raise ValueError("wrong executable")
    if (
        set(manifest) != {"schema_version", "git_head", "revision", "tasks"}
        or manifest["schema_version"] != 1
        or reference.get("revision") != manifest["revision"]
        or reference.get("git_head") != manifest["git_head"]
    ):
        raise ValueError("wrong manifest or reference pins")
    tasks = manifest["tasks"]
    if not tasks or any(set(t) != {"id", "question"} for t in tasks):
        raise ValueError("expected an unlabeled diagnostic manifest")
    if len({t["id"] for t in tasks}) != len(tasks) or set(reference["results"]) != {
        t["id"] for t in tasks
    }:
        raise ValueError("task identity mismatch")
    for result in reference["results"].values():
        if (
            result.get("revision") != manifest["revision"]
            or result.get("status") not in {"ok", "partial"}
            or not isinstance(result.get("citations"), list)
        ):
            raise ValueError("invalid frozen reference result")
    if (
        subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=repo, text=True, timeout=10
        ).strip()
        != manifest["git_head"]
    ):
        raise ValueError("wrong repository checkout")


def worker(binary, repo, revision, jobs, done, stop, deadline, request_timeout, factory):
    rows = []
    transport = None
    recovering = False
    with ExitStack() as stack:
        while not done.is_set() or not jobs.empty():
            try:
                client, offered, enqueued, payload, expected = jobs.get(timeout=0.02)
            except queue.Empty:
                continue
            started = time.monotonic()
            if stop.is_set() or started >= deadline:
                rows.append({"client": client, "outcome": "cancelled_cap"})
                continue
            outcome = "verified"
            try:
                if transport is None:
                    transport = factory(
                        binary, repo, timeout=min(request_timeout, deadline - started)
                    )
                    stack.enter_context(transport)
                    caps = transport({"schema_version": 1, "operation": "capabilities"})
                    if caps["revision"] != revision:
                        raise ValueError("unexpected revision")
                remaining = deadline - time.monotonic()
                if remaining <= 0 or stop.is_set():
                    raise TimeoutError
                transport.timeout = min(request_timeout, remaining)
                response = transport(payload)
                if response["revision"] != revision:
                    outcome = "stale"
                elif (
                    response["status"] != expected["status"]
                    or response["result"]["citations"] != expected["citations"]
                ):
                    outcome = "mismatch"
            except TimeoutError:
                outcome = "timeout"
            except (ValueError, KeyError, OSError, subprocess.SubprocessError) as exc:
                outcome = "stale" if "revision" in str(exc) else "error"
            ended = time.monotonic()
            rows.append(
                {
                    "client": client,
                    "outcome": outcome,
                    "dispatch": enqueued - offered,
                    "queue": started - enqueued,
                    "service": ended - started,
                    "total": ended - offered,
                    "recovery": recovering and outcome == "verified",
                }
            )
            if outcome != "verified":
                stack.close()
                transport = None
                recovering = True
            else:
                recovering = False
    return rows


def measure(
    binary,
    repo,
    manifest,
    reference,
    args,
    *,
    factory=PersistentRequest,
    resources_factory=Resources,
):
    if (
        args.clients not in (100, 250, 500, 1000)
        or args.workers not in (1, 2)
        or not 1 <= args.rounds <= 100
        or not 1 <= args.queue_cap <= 10000
        or not math.isfinite(args.arrival_rate)
        or not 0 < args.arrival_rate <= 10000
        or not math.isfinite(args.request_timeout)
        or not 0 < args.request_timeout <= 20
    ):
        raise ValueError("invalid workload bounds")
    limits = {
        key: getattr(args, key)
        for key in ("wall_seconds", "cpu_seconds", "rss_mib", "io_mib", "disk_mib")
    }
    if any(not math.isfinite(value) or value <= 0 for value in limits.values()):
        raise ValueError("invalid resource cap")
    validate(binary, repo, manifest, reference)
    resources = resources_factory(repo, limits)
    jobs = queue.Queue(maxsize=args.queue_cap)
    done, stop = threading.Event(), threading.Event()
    started = time.monotonic()
    deadline = started + args.wall_seconds
    caps_hit = set()
    rows = []
    tasks = manifest["tasks"]
    max_depth = 0

    def sample_caps():
        # Process accounting must not stall workload dispatch. Caps remain
        # active while the queue drains, including failed and slow calls.
        try:
            while not stop.is_set():
                caps_hit.update(resources.sample())
                if caps_hit:
                    stop.set()
                stop.wait(0.1)
        except BaseException:
            stop.set()
            raise

    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers + 1) as pool:
        monitor = pool.submit(sample_caps)
        futures = [
            pool.submit(
                worker,
                binary,
                repo,
                manifest["revision"],
                jobs,
                done,
                stop,
                deadline,
                args.request_timeout,
                factory,
            )
            for _ in range(args.workers)
        ]
        try:
            for index in range(args.clients * args.rounds):
                client = index % args.clients
                due = started + index / args.arrival_rate
                while not stop.is_set():
                    now = time.monotonic()
                    if now >= deadline:
                        caps_hit.add("wall_seconds")
                        stop.set()
                    if now >= due or stop.is_set():
                        break
                    time.sleep(min(due - now, 0.02))
                if stop.is_set():
                    rows.append({"client": client, "outcome": "not_admitted_cap"})
                    continue
                task = tasks[index % len(tasks)]
                payload = {
                    "schema_version": 1,
                    "operation": "search",
                    "revision": manifest["revision"],
                    "request": task["question"],
                    "limit": 10,
                }
                try:
                    jobs.put_nowait(
                        (client, due, time.monotonic(), payload, reference["results"][task["id"]])
                    )
                    max_depth = max(max_depth, jobs.qsize())
                except queue.Full:
                    rows.append({"client": client, "outcome": "dropped_queue"})
            done.set()
            while any(not f.done() for f in futures):
                if time.monotonic() >= deadline:
                    caps_hit.add("wall_seconds")
                if caps_hit:
                    stop.set()
                concurrent.futures.wait(futures, timeout=0.1)
        finally:
            done.set()
            stop.set()
        monitor.result()
        for future in futures:
            rows.extend(future.result())
    caps_hit.update(resources.sample())
    elapsed = time.monotonic() - started
    validate(binary, repo, manifest, reference)
    if len(rows) != args.clients * args.rounds:
        raise ValueError("unaccounted simulated participants")
    return {
        "schema": "reader-capacity/v1",
        "scope": "simulated-clients",
        "clients": args.clients,
        "readers": args.workers,
        "rounds": args.rounds,
        "arrival_rate": args.arrival_rate,
        "queue_cap": args.queue_cap,
        "max_observed_queue_depth": max_depth,
        "request_timeout_seconds": args.request_timeout,
        "seconds_including_shutdown": elapsed,
        "resource_caps": limits,
        "resource_peaks": resources.peak,
        "resource_unavailable": sorted(resources.unavailable),
        "caps_hit": sorted(caps_hit),
        **summarize(rows, args.clients, args.rounds, elapsed),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("manifest", "reference", "binary", "repo"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--clients", type=int, choices=(100, 250, 500, 1000), default=100)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--workers", type=int, choices=(1, 2), default=1)
    parser.add_argument("--arrival-rate", type=float, default=100)
    parser.add_argument("--queue-cap", type=int, default=100)
    parser.add_argument("--request-timeout", type=float, default=5)
    parser.add_argument("--wall-seconds", type=float, default=30)
    parser.add_argument("--cpu-seconds", type=float, default=60)
    parser.add_argument("--rss-mib", type=float, default=1024)
    parser.add_argument("--io-mib", type=float, default=1024)
    parser.add_argument("--disk-mib", type=float, default=256)
    args = parser.parse_args()
    print(
        json.dumps(
            measure(
                args.binary.resolve(),
                args.repo.resolve(),
                json.loads(args.manifest.read_bytes()),
                json.loads(args.reference.read_bytes()),
                args,
            ),
            sort_keys=True,
            allow_nan=False,
        )
    )


if __name__ == "__main__":
    main()
