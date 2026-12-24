"""Temporary: cost of an ordinary command's open, before and after."""
import concurrent.futures, fcntl, json, os, sqlite3, statistics, subprocess, sys, time
from pathlib import Path

SESSIONS, HISTORY, PENDING, SAMPLES = 80, 20000, 120, 40
from fixture import run


def stamp_overdue(repo):
    db = sqlite3.connect(repo / ".aethyme/broker.db", timeout=60)
    db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('gc.worker_due_check.next_ms', '0')")
    db.commit()
    db.close()


def rows(repo):
    log = repo / ".aethyme/logs/command-metrics.jsonl"
    return [json.loads(line) for line in log.read_text().splitlines() if line]


def summary(values):
    ordered = sorted(values)
    return {"n": len(ordered), "p50": round(statistics.median(ordered), 1),
            "p90": round(ordered[int(0.9 * (len(ordered) - 1))], 1), "max": round(ordered[-1], 1)} if ordered else {"n": 0}


def sample(env, repo, binary, overdue):
    before, walls = len(rows(repo)), []
    for i in range(SAMPLES):
        if overdue:
            stamp_overdue(repo)
        walls.append(run(env, repo, binary, "broker", "advanced", "leases", "claim", f"f{i}.txt", "--session", "1"))
        if overdue:
            time.sleep(1.5)
    time.sleep(10)
    new = rows(repo)[before:]
    claims = [r for r in new if "leases" in r["command"]]
    out = {"wall_ms": summary(walls)}
    for span in ("open_gc_worker_admission", "broker_open_recovery", "worker_admission_due_checks",
                 "worker_admission_cleanup_outbox"):
        out[span] = summary([r.get("phase_timings_ms", {}).get(span, 0) for r in claims])
    checks = [r for r in new if r["command"] == "gc.__check-due"]
    out["check_process_wall_ms"] = summary([r["duration_ms"] for r in checks])
    return out
