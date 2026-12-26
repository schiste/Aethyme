"""Local transactional measurement ledger. No command execution or transport."""

import hashlib
import json
import re
import sqlite3
import time
from fractions import Fraction
from pathlib import Path

from . import _captures
from .reports import judge, measurements, number, opportunities


def digest(value):
    return hashlib.sha256(
        json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def evaluator():
    root = Path(__file__).parent
    return digest({p.name: p.read_text() for p in root.glob("*.py")})


def execute(path, action, data):
    if action == "observe":
        return opportunities(data)
    db = sqlite3.connect(path, timeout=1)
    try:
        with db:
            db.execute("BEGIN IMMEDIATE")
            db.execute(
                "CREATE TABLE IF NOT EXISTS ledger (id INTEGER PRIMARY KEY, state TEXT NOT NULL)"
            )
            rows = {
                key: json.loads(value) for key, value in db.execute("SELECT id,state FROM ledger")
            }
            if action == "history":
                return [r["public"] for r in rows.values()]
            if action == "plan":
                if (
                    data["primary"] not in ("recall", "ndcg", "grounded_answer")
                    or not data["hypothesis"].strip()
                    or not data["subsystem"].strip()
                ):
                    raise ValueError("missing plan")
                if (
                    not all(
                        re.fullmatch("[0-9a-f]{64}", data[k])
                        for k in ("workload", "criteria", "candidate", "independent")
                    )
                    or data["criteria"] != evaluator()
                ):
                    raise ValueError("unpinned")
                if (
                    number(data["minimum_gain"]) >= 1
                    or not number(data["budget"])
                    or not number(data["max_ms"])
                ):
                    raise ValueError("budget")
                prior = [
                    r
                    for r in rows.values()
                    if r["plan"]["workload"] == data["workload"]
                    and r["plan"]["primary"] == data["primary"]
                ]
                if prior and prior[-1]["public"]["stage"] not in ("verified", "reverted"):
                    prior[-1]["public"]["duplicates"] += 1
                    state = prior[-1]
                    duplicate = True
                else:
                    key = len(rows) + 1
                    state = {
                        "plan": data,
                        "collector": _captures.enabled(path),
                        "start": time.time_ns(),
                        "public": {
                            "schema_version": 1,
                            "id": key,
                            "stage": "planned",
                            "attempt": len(prior) + 1,
                            "duplicates": 0,
                            "cost": 0,
                            "duration_ms": 0,
                            "verified_gain": False,
                            "persistence": None,
                        },
                    }
                    duplicate = False
            else:
                state = rows[data["id"]]
                if action in ("run", "verify", "followup"):
                    if _captures.enabled(path) != state.get("collector", False):
                        raise ValueError("capture mode changed")
                    if state.get("collector"):
                        identity = _captures.read(
                            path, state["public"]["id"], action, digest([action, data])
                        )
                        receipt = digest({"capture": identity})
                        if any(receipt in row.get("used", ()) for row in rows.values()):
                            raise ValueError("replayed evidence")
                        state["pending_capture"] = receipt
                transition(state, action, data)
                state["generation"] = state.get("generation", 0) + 1
                duplicate = False
            public = state["public"]
            db.execute(
                "INSERT OR REPLACE INTO ledger VALUES (?,?)",
                (public["id"], json.dumps(state, allow_nan=False)),
            )
            return public | {"duplicate_rejected": duplicate, "pin": digest(state["plan"])}
    finally:
        db.close()


def transition(state, action, data):
    plan = state["plan"]
    p = state["public"]
    if data["pin"] != digest(plan):
        raise ValueError("criteria changed")
    if action == "revert" and data["reason"] in ("budget", "regression", "manual", "drift"):
        p.update(stage="reverted", reason=data["reason"], verified_gain=False)
        return
    if evaluator() != plan["criteria"]:
        raise ValueError("evaluator drift")
    if action == "pause" and p["stage"] not in ("paused", "verified", "reverted"):
        state["resume"] = p["stage"]
        p["stage"] = "paused"
        return
    if action == "resume" and p["stage"] == "paused":
        p["stage"] = state.pop("resume")
        return
    expected = {
        "baseline": "planned",
        "run": "baseline",
        "compare": "run",
        "verify": "compare",
        "followup": "verified",
    }
    if action not in expected or expected[action] != p["stage"]:
        raise ValueError("out of order or duplicate")
    if action == "compare":
        p.update(state["result"], stage="compare")
        return
    if (
        data["workload"] != plan["workload"]
        or data["criteria"] != plan["criteria"]
        or data["independent"] != plan["independent"]
    ):
        raise ValueError("drift")
    if data["candidate"] != plan["candidate"]:
        raise ValueError("candidate drift")
    # Add the decimal representations of incoming JSON numbers. Carry the
    # exact subtotal between transactions, even if public history rounds it.
    totals = state.setdefault("exact_totals", {})
    for field, cap in (("cost", "budget"), ("duration_ms", "max_ms")):
        prior = Fraction(totals.get(field, str(p[field])))
        total = prior + Fraction(str(number(data[field])))
        if total > Fraction(str(plan[cap])):
            raise ValueError("over budget")
        totals[field] = str(total)
        p[field] = total.numerator if total.denominator == 1 else float(total)
    if action == "baseline":
        baseline = number(data["baseline"])
        if baseline > 1:
            raise ValueError("baseline range")
        state["baseline"] = baseline
        p["stage"] = "baseline"
        return
    if state.get("collector"):
        receipt = state.pop("pending_capture")
    else:
        receipt = digest(measurements(data["report"], plan["primary"]))
    if receipt in state.setdefault("used", []):
        raise ValueError("replayed evidence")
    state["used"].append(receipt)
    result = judge(plan, data["report"], state["baseline"])
    if action == "run":
        state["result"] = result
        p["stage"] = "run"
    elif action == "verify":
        p["verified_gain"] = (
            p["decision"] == result["decision"] == "improved"
            and not p["physical_unknown"]
            and not result["physical_unknown"]
        )
        p["verification"] = result["decision"]
        p["verification_quality"] = result["quality"]
        p["verification_regressed_slices"] = result["regressed_slices"]
        p["verification_physical_unknown"] = result["physical_unknown"]
        p["stage"] = "verified"
        p["cycle_ms"] = (time.time_ns() - state["start"]) // 1_000_000
    else:
        p["persistence"] = result["decision"]
