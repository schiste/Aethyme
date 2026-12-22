"""Fixed-configuration stdin adapter for the transactional improvement ledger."""

import fcntl
import json
import sqlite3
import sys

from . import digest, execute
from .controller_config import _config, _current

MAX_INPUT = 4096
ACTIONS = {"pause", "resume", "inspect", "plan", "baseline", "start", "stop", "compare", "verify"}


def _act_locked(action, revision, ledger, evidence, binding):
    stored, fresh_revision = _current(ledger, binding)
    if action == "inspect":
        if not stored:
            return {"ok": True, "status": "ready", "revision": fresh_revision}
        public = stored["public"]
        return {
            "ok": True,
            "status": public["stage"],
            "revision": fresh_revision,
            "gain": public.get("delta"),
            "verified_gain": public.get("verified_gain", False),
            "decision": public.get("decision"),
            "verification": public.get("verification"),
            "cost": public["cost"],
            "duration_ms": public["duration_ms"],
        }
    if action == "plan":
        if (
            revision != fresh_revision
            or stored
            and stored["public"]["stage"] not in ("verified", "reverted")
        ):
            raise ValueError("stale revision or active experiment")
        plan = dict(evidence["plan"])
        if "id" in plan or "pin" in plan:
            raise ValueError("evidence cannot override ledger identity")
        plan["_experiment_binding"] = binding
        execute(ledger, "plan", plan)
    else:
        parts = revision.split(":", 2) if isinstance(revision, str) else []
        fresh_parts = fresh_revision.split(":", 2)
        if not stored or len(parts) != 3 or parts[:2] != fresh_parts[:2]:
            raise ValueError("stale revision")
        if stored["public"]["stage"] in ("verified", "reverted"):
            raise ValueError("experiment already complete")
        if action != "stop" and (
            parts[2] != binding or stored["plan"].get("_experiment_binding") != binding
        ):
            raise ValueError("evidence or config changed")
        payload = {"id": stored["public"]["id"], "pin": digest(stored["plan"])}
        mapping = {
            "baseline": "baseline",
            "start": "run",
            "stop": "revert",
            "pause": "pause",
            "resume": "resume",
            "compare": "compare",
            "verify": "verify",
        }
        if action in ("baseline", "start", "verify"):
            data = dict(
                evidence[{"baseline": "baseline", "start": "run", "verify": "verify"}[action]]
            )
            if "id" in data or "pin" in data:
                raise ValueError("evidence cannot override ledger identity")
            payload.update(data)
        if action == "stop":
            payload["reason"] = "manual"
        execute(ledger, mapping[action], payload)
    updated, new_revision = _current(ledger, binding)
    public = updated["public"]
    return {
        "ok": True,
        "status": public["stage"],
        "revision": new_revision,
        "gain": public.get("delta"),
        "verified_gain": public.get("verified_gain", False),
        "decision": public.get("decision"),
        "verification": public.get("verification"),
        "cost": public["cost"],
        "duration_ms": public["duration_ms"],
    }


def act(action, revision=None):
    if action not in ACTIONS:
        raise ValueError("invalid action")
    ledger, _, _ = _config()
    with open(str(ledger) + ".lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            current, evidence, binding = _config()
            if current != ledger:
                raise ValueError("ledger changed")
            return _act_locked(action, revision, ledger, evidence, binding)
        finally:
            fcntl.flock(lock, fcntl.LOCK_UN)


def main():
    try:
        raw = sys.stdin.buffer.readline(MAX_INPUT + 1)
        if len(raw) > MAX_INPUT or not raw.endswith(b"\n"):
            raise ValueError("input too large")
        request = json.loads(raw)
        if not isinstance(request, dict) or set(request) - {"action", "revision"}:
            raise ValueError("invalid request")
        result = act(request.get("action"), request.get("revision"))
        print(json.dumps(result, allow_nan=False, separators=(",", ":")))
        return 0
    except (ValueError, KeyError, TypeError, OSError, sqlite3.Error):
        print('{"ok":false,"status":"failed"}')
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
