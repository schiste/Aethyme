"""Bounded discrete-event scenarios. Nothing here starts a participant process."""
import argparse
import hashlib
import json
import math
import os
import random
from pathlib import Path

POPULATIONS = (1, 10, 50, 100, 250, 500, 1000)
PROFILES = ("hot", "disjoint", "sparse", "dense", "rebase", "offline", "crash",
            "cpu", "memory", "slow_disk", "low_space", "interrupted", "no_capacity")
POLICY = {"seed": 2466, "workers": 2, "memory_mib": 128, "disk_mib": 64,
          "warn_wait_ms": 5000, "stop_wait_ms": 30000, "stop_retries": 4}
UNKNOWN = ("rss_peak_bytes", "marginal_rss_bytes", "cpu_ms", "read_bytes", "written_bytes",
           "temporary_bytes", "retained_bytes", "engine_ms", "dependency_ms")


def simulate(n, profile, cache):
    if n not in POPULATIONS or profile not in PROFILES or cache not in ("cold", "warm"):
        raise ValueError("unapproved scenario")
    rng = random.Random(POLICY["seed"])
    slots = POLICY["workers"]
    if profile in ("hot", "cpu", "memory"):
        slots = 1
    if profile in ("low_space", "no_capacity"):
        slots = 0
    ready = [0] * slots
    waits, latency = [], []
    retries = recovery = logical = written = 0
    stop = profile if not slots else None
    offline = n // 2 if profile == "offline" else 0
    active = n - offline
    for actor in range(active):
        if stop:
            break
        if profile == "interrupted" and actor == active // 2:
            stop = "interrupted"
            break
        lane = ready.index(min(ready))
        wait = ready[lane]
        if wait > POLICY["stop_wait_ms"]:
            stop = "starvation"
            break
        # One logical change. Rebase repeats the write, crash forces journal recovery.
        size = {"sparse": 64, "dense": 65536}.get(profile, 4096)
        retry = rng.randint(1, POLICY["stop_retries"]) if profile == "rebase" else 0
        if profile == "crash" and actor == 0:
            retry, recovery = 1, 50
            wait += recovery
        engine = rng.randint(1, 4) * (3 if profile == "cpu" else 1)
        io = math.ceil(size / 4096) * (80 if profile == "slow_disk" else 1)
        if profile == "memory":
            io += 8
        ready[lane] = wait + (engine + io) * (1 + retry) + (10 if cache == "cold" else 0)
        logical += size
        written += size * (1 + retry)
        retries += retry
        waits.append(wait)
        latency.append(ready[lane])
    latency.sort()
    count = len(latency)
    # Jain's index on inverse slowdown, including unserved active clients as zero.
    service = [1 / (1 + wait) for wait in waits]
    return {
        "profile": profile, "cache": cache, "simulated": n, "active": active,
        "offline": offline, "executing_peak": min(count, slots),
        "queued_initial": max(0, active - slots), "completed": count,
        "coverage": count / active, "stop": stop,
        "warning": max(waits, default=0) >= POLICY["warn_wait_ms"] or bool(stop),
        "throughput_per_s": count * 1000 / max(latency) if count else None,
        "latency_ms": {f"p{p}": latency[math.ceil(count * p / 100) - 1] if count else None
                       for p in (50, 95, 99)},
        "fairness": sum(service)**2 / (active * sum(x*x for x in service)) if count else None,
        "starved": active - count if stop == "starvation" else 0,
        "max_served_wait_ms": max(waits, default=None), "retries": retries,
        "recovery_ms": recovery or None, "write_amplification": written / logical if logical else None,
        "model_logical_bytes": logical, "model_written_bytes": written,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--simulate", action="store_true", required=True)
    args = parser.parse_args()
    if not args.simulate or os.getenv("AETHYME_KNOWLEDGE_M1") != "1":
        parser.error("disabled by default")
    rows = [simulate(n, profile, cache) for profile in PROFILES
            for n in POPULATIONS for cache in ("cold", "warm")]
    print(json.dumps({"schema": 1, "source": "simulation", "qualified": False,
                      "model_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                      "conditions": POLICY, "unknown_physical_metrics": UNKNOWN,
                      "samples": len(rows), "rows": rows}, sort_keys=True))


if __name__ == "__main__":
    main()
