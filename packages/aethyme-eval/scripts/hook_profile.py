"""Private host-side measurements for an isolated, installed hook trial."""

import json
import os
import subprocess
import time
import uuid
from pathlib import Path


def invoke(args, arm, phase, question, host, metrics):
    binary = (args.old if arm == "old" else args.new).resolve(strict=True)
    # Each arm may bring its own shim and warm-scope setting, so a comparison
    # can cover the whole installed path and not only the binary.
    old = arm == "old"
    hook = (getattr(args, "old_hook", None) if old else None) or args.hook
    warm = not old or getattr(args, "old_warm", False)
    trace = str(uuid.uuid4())
    payload = json.dumps(
        {"cwd": os.getcwd(), "hook_event_name": "UserPromptSubmit", "prompt": question}
    ).encode()
    env = {
        **os.environ,
        "PATH": str(binary.parent) + os.pathsep + os.environ["PATH"],
        "AETHYME_BIN": str(binary),
        "AETHYME_MEASURE_OUTPUT": "1",
        "AETHYME_KNOWLEDGE_TRACE": trace,
        "AETHYME_KNOWLEDGE_WARM_SCOPE": "1" if warm else "0",
    }
    for gate in ("M0", "K4", "K5", "K6", "K6_AUTO"):
        env["AETHYME_KNOWLEDGE_" + gate] = "1"
    outcome = "silent" if phase == "repeat" else "ok"
    print(
        json.dumps(
            {
                "invocation_id": trace,
                "surface": "hook.UserPromptSubmit",
                "stage": "terminal",
                "ts_ms": time.time_ns() // 1000000,
                "outcome": outcome,
            }
        ),
        file=host,
        flush=True,
    )
    with args.log.open("rb") as log:
        log.seek(0, 2)
        start = time.perf_counter()
        proc = subprocess.run(
            ["/bin/bash", str(hook), "UserPromptSubmit"],
            env=env,
            input=payload,
            capture_output=True,
            timeout=20,
            check=True,
        )
        wall = (time.perf_counter() - start) * 1000
        if os.fstat(log.fileno()).st_ino != args.log.stat().st_ino:
            raise ValueError("metric file rotated")
        rows = [
            r
            for r in map(json.loads, log)
            if r.get("knowledge_trace") == trace and r.get("command") == "hook.UserPromptSubmit"
        ]
    if len(rows) != 1 or str(rows[0].get("session_id")) != args.session:
        raise ValueError("ambiguous or missing hook event")
    row = rows[0]
    if row["output_bytes"] != len(proc.stdout):
        raise ValueError("hook output discrepancy")
    print(
        json.dumps(
            {
                k: row.get(k)
                for k in (
                    "command",
                    "knowledge_trace",
                    "ts",
                    "knowledge_delivery",
                    "hook_delivery",
                    "exit",
                )
            }
        ),
        file=metrics,
        flush=True,
    )
    d, p = row["knowledge_delivery"], row["phase_timings_ms"]
    observation = {
        "arm": arm,
        "phase": phase,
        "wall": wall,
        "cpu": sum(row["cpu_ms"].values()),
        "rss": row["peak_rss_bytes"],
        "broker": p["broker_open"],
        "database": p.get("broker_open_database"),
        "git_processes": git_children(row, "phase_counts"),
        "git_ms": git_children(row, "phase_timings_ms"),
        "graph": p.get("knowledge_hook_delta", 0),
        "duration": row["duration_ms"],
        "shim_lead": row.get("hook_shim_lead_ms"),
        "mode": d["mode"],
        "included": d["included"],
        "output": len(proc.stdout),
        "delivery": row["hook_delivery"],
        "profiling": row["knowledge_coverage"],
        "branch_checked": "knowledge_branch_identity" in row.get("knowledge_phase_us", {}),
    }
    return observation, evidence(proc.stdout)


def git_children(row, field):
    """A recorded phase set without Git children means none ran, not unknown."""
    recorded = row.get(field)
    return recorded.get("subprocess_git", 0) if recorded else None


def evidence(raw):
    if not raw:
        return None
    content = json.loads(raw)["hookSpecificOutput"]["additionalContext"]
    for line in content.splitlines():
        if line.startswith("{") and '"untrusted_evidence"' in line:
            return json.loads(line)
    return None


def build(path):
    import hashlib

    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()
