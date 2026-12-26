"""Close one agent and take its usage and logs from the native session files."""

from __future__ import annotations

import shutil
from pathlib import Path

from ..shared.usage import add_known, native_usage
from .chau7 import Chau7Error
from .model import SuiteError
from .nativelog import find_logs

MEASURES = ("input", "cached", "output", "cache_write", "total", "turns", "tool_calls")


def usage_of(logs: list) -> dict:
    """Summed over the primary log and its subagents; anything unreadable stays `None`."""
    found = [native_usage(path) for path in logs]
    if not found or found[0] is None:
        return dict.fromkeys(MEASURES)
    found = [item for item in found if item]
    result = {key: add_known(item[key] for item in found) for key in MEASURES[:3]}
    result["total"] = add_known(item["total"] for item in found)
    written = [item["cache_write"] for item in found]
    result["cache_write"] = add_known(written)
    result["turns"] = add_known(item["model_calls"] for item in found)
    result["tool_calls"] = add_known(item["tool_calls"] for item in found)
    return result


class UnconfirmedClose(SuiteError):
    """The runner must retain this attempt until closure is confirmed."""


def close(agent: dict, backend) -> None:
    """Close only what this run launched; a failed close is retried by `run-clean`."""
    if agent.get("handle") and not agent.get("closed"):
        try:
            backend.close(agent, agent["handle"])
            agent["closed"] = True
            agent.pop("close_error", None)
        except (Chau7Error, OSError) as error:
            agent["close_error"] = str(error)[:200]


def collect(agent: dict, backend, attempt_dir: Path) -> None:
    close(agent, backend)
    if agent.get("handle") and not agent.get("closed"):
        raise UnconfirmedClose(f"cannot close {agent['key']}: {agent['close_error']}")
    logs = find_logs(agent)  # after closing: the log is final now
    agent["usage"] = usage_of(logs)
    target = attempt_dir / "telemetry" / agent["slot"] / "native"
    target.mkdir(parents=True, exist_ok=True)
    for path in logs:
        shutil.copyfile(path, target / Path(path).name)
