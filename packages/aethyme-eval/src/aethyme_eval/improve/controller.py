"""Fixed-configuration stdin adapter for the transactional improvement ledger."""

import fcntl
import hashlib
import json
import os
import sqlite3
import sys
from pathlib import Path

from . import digest, execute

MAX_INPUT = 4096
ACTIONS = {"pause", "resume", "inspect", "plan", "baseline", "start", "stop", "compare", "verify"}
EVIDENCE_KEYS = ("plan", "baseline", "run", "verify")


def _hash(value):
    return hashlib.sha256(
        json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def _config():
    raw_path = os.environ.get("CHAU7_EXPERIMENT_CONFIG", "")
    path = Path(raw_path)
    if not raw_path or not path.is_absolute() or path.is_symlink() or not path.is_file():
        raise ValueError("config unavailable")
    config = json.loads(path.read_text())
    root = Path(config["knowledge_root"]).resolve(strict=True)
    playground = Path(config["playground_root"]).resolve(strict=True)
    candidate = Path(config["candidate_path"]).resolve(strict=True)
    ledger = Path(config["ledger"])
    config_dir = path.parent.resolve(strict=True)
    if (
        Path.cwd().resolve(strict=True) != root
        or root == playground
        or not candidate.exists()
        or not root.is_dir()
        or not playground.is_dir()
        or root in playground.parents
        or playground in root.parents
    ):
        raise ValueError("knowledge and Playground roots must be disjoint")
    if candidate == playground or playground not in candidate.parents:
        raise ValueError("candidate must be inside isolated Playground")
    if (
        not ledger.is_absolute()
        or ledger.parent.resolve(strict=True) != config_dir
        or ledger.is_symlink()
        or Path(str(ledger) + ".lock").is_symlink()
        or config_dir in (root, playground)
        or root in config_dir.parents
        or playground in config_dir.parents
    ):
        raise ValueError("ledger must be a nonsymlink sibling of config")
    if config.get("schema") != "chau7.experiment/1":
        raise ValueError("unsupported config")
    evidence = {}
    for key in EVIDENCE_KEYS:
        item = Path(config["evidence"][key])
        if (
            not item.is_absolute()
            or item.is_symlink()
            or not item.is_file()
            or item.resolve(strict=True).parent != config_dir
        ):
            raise ValueError("evidence must be a nonsymlink sibling file")
        evidence[key] = json.loads(item.read_text())
    binding = _hash({"config": config, "evidence": evidence})
    return ledger, evidence, binding


def _current(ledger, binding):
    db = sqlite3.connect(ledger, timeout=1)
    try:
        try:
            row = db.execute("SELECT state FROM ledger ORDER BY id DESC LIMIT 1").fetchone()
        except sqlite3.OperationalError as exc:
            if "no such table" not in str(exc):
                raise
            row = None
    finally:
        db.close()
    if not row:
        return None, f"0:{binding}"
    stored = json.loads(row[0])
    state_hash = _hash(stored)
    return stored, f"{stored['public']['id']}:{state_hash}:{binding}"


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
