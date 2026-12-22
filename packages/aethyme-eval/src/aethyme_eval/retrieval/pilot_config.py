"""Frozen offline pilot inputs and content identities."""

import hashlib
import json
import stat
from pathlib import Path

from .evidence_cost import TARIFF
from .evidence_trials import ARMS, validate
from .pilot_fixture import AGENT, VERIFIER

CAPS = {
    "max_attempts": 30,
    "max_tokens": 1_000_000,
    "wall_seconds": 3600,
    "attempt_seconds": 300,
    "max_output_bytes": 1_048_576,
    "max_snapshot_bytes": 100_000_000,
    "max_nanousd": 10**12,
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def snapshot_digest(root: Path, limit: int):
    """Hash a bounded plain directory tree, including relative names and modes."""
    if not root.is_dir() or root.is_symlink():
        raise ValueError("invalid snapshot")
    entries = []
    size = 0
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        mode = path.lstat().st_mode
        if ".git" in relative.parts or not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
            raise ValueError("snapshot must contain only regular files and directories")
        payload = None
        if stat.S_ISREG(mode):
            size += path.stat().st_size
            if size > limit:
                raise ValueError("snapshot byte cap")
            payload = digest(path.read_bytes())
        entries.append([relative.as_posix(), stat.S_IMODE(mode), payload])
        if len(entries) > 20_000:
            raise ValueError("snapshot entry cap")
    return digest(json.dumps(entries, separators=(",", ":"), ensure_ascii=True).encode())


def check_config(config, frozen, snapshot, agent, verifier):
    """Validate all identities before admitting any adapter calls."""
    if not isinstance(config, dict):
        raise TypeError("invalid config")
    for key, upper in CAPS.items():
        minimum = 0 if key == "max_nanousd" else 1
        if type(config.get(key)) is not int or not minimum <= config[key] <= upper:
            raise ValueError("invalid pilot cap")
    for key in ("model", "tools", "revision"):
        if not isinstance(config.get(key), str) or not config[key]:
            raise ValueError("missing pilot identity")
    if config.get("offline") is not True:
        raise ValueError("only offline adapters are supported")
    mode = config.get("adapter_mode")
    if mode not in ("synthetic", "trusted_offline"):
        raise ValueError("explicit adapter mode required")
    if mode == "synthetic" and (
        agent != AGENT or verifier != VERIFIER or config["max_nanousd"] != 0
    ):
        raise ValueError("synthetic mode requires bundled adapters and zero budget")
    if mode == "trusted_offline" and config["max_nanousd"] == 0:
        raise ValueError("external adapters require an explicit modeled budget")
    if (
        config.get("freeze_sha256") != digest(frozen)
        or config.get("snapshot_sha256") != snapshot_digest(snapshot, config["max_snapshot_bytes"])
        or config.get("agent_sha256") != digest(agent)
        or config.get("verifier_sha256") != digest(verifier)
        or agent == verifier
    ):
        raise ValueError("pilot identity mismatch")
    runs = {arm: {"sha256": digest(frozen), "results": {}} for arm in ARMS}
    tasks = validate(frozen, runs)
    if len(tasks) > 6:
        raise ValueError("pilot permits at most six tasks")
    for task in tasks:
        if (
            task["revision"] != config["revision"]
            or task["verifier"] != config["verifier_sha256"]
            or task["budget"] > config["max_tokens"]
            or not isinstance(task.get("prompt"), str)
            or not task["prompt"]
            or len(task["prompt"].encode()) > 64_000
            or type(task.get("critical", False)) is not bool
        ):
            raise ValueError("pilot task pin mismatch")
        if TARIFF not in task:
            raise ValueError("pilot requires explicitly frozen token prices")
        if any(task[TARIFF].values()) != (mode == "trusted_offline"):
            raise ValueError("zero-price tariff reserved for synthetic fixtures")
    return tasks


def arm_order(index):
    """Rotate which arm is first across a fixed task order."""
    return ARMS[index % len(ARMS) :] + ARMS[: index % len(ARMS)]
