"""Validate host-selected experiment inputs and pin the ledger before transitions."""

import hashlib
import json
import os
import sqlite3
from pathlib import Path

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
