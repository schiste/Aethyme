"""Concurrent command windows and independent integrity checks for the fixture."""

import json
import sqlite3
import threading
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing

if __package__:
    from .writer_fixture import run
else:
    from writer_fixture import run


def claim(binary, env, session, checkout, barrier):
    barrier.wait(timeout=10)
    process, started, ended = run(
        checkout,
        env,
        binary,
        "broker",
        "advanced",
        "leases",
        "claim",
        "shared.txt",
        "--session",
        session,
        "--json",
        check=False,
        rendezvous=barrier,
    )
    response = json.loads(process.stdout) if process.returncode == 0 else {}
    accepted = (
        response.get("accepted") is True
        and str(response.get("session_id")) == session
        and response.get("path") == "shared.txt"
    )
    return {
        "session": session,
        "exit": process.returncode,
        "accepted": accepted,
        "warning_count": len(response.get("warnings", [])),
        "started_ns": started,
        "ended_ns": ended,
        "wall_ms": (ended - started) / 1e6,
    }


def claim_pair(binary, env, sessions):
    barrier = threading.Barrier(2)
    with ThreadPoolExecutor(max_workers=2) as pool:
        futures = [
            pool.submit(claim, binary, env, session, checkout, barrier)
            for session, checkout in sessions
        ]
        rows = [future.result() for future in futures]
    overlap_ms = (
        min(row["ended_ns"] for row in rows) - max(row["started_ns"] for row in rows)
    ) / 1e6
    if overlap_ms <= 0 or not all(row["accepted"] for row in rows):
        raise RuntimeError(f"Concurrent claims did not complete successfully with overlap: {rows}")
    return {"overlap_ms": overlap_ms, "commands": rows}


def verify_leases(binary, repo, env, expected):
    proc, _, _ = run(repo, env, binary, "broker", "advanced", "leases", "--json")
    report = json.loads(proc.stdout)
    holders = [
        str(lease["session_id"]) for lease in report["leases"] if lease["path"] == "shared.txt"
    ]
    overlaps = {
        frozenset((str(pair["session_a"]), str(pair["session_b"])))
        for pair in report["overlaps"]
        if pair["path"] == "shared.txt"
    }
    expected_overlaps = {frozenset(expected)} if len(expected) == 2 else set()
    if sorted(holders) != sorted(expected) or overlaps != expected_overlaps:
        raise RuntimeError(f"Unexpected durable leases or overlap: {report}")


def verify_database(repo):
    path = repo / ".aethyme/broker.db"
    if not path.is_file():
        raise RuntimeError("Private broker database missing")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        rows = db.execute("PRAGMA quick_check").fetchall()
    if rows != [("ok",)]:
        raise RuntimeError(f"Broker SQLite integrity failure: {rows}")
