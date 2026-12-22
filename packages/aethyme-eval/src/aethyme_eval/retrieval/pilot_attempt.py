"""Run one fresh workspace and verify its resulting outcome independently."""

import json
import shutil
import time
import uuid

from .evidence_cost import KEYS, TARIFF, check_vector
from .evidence_trials import PINS, VERDICTS
from .pilot_config import snapshot_digest
from .pilot_process import invoke


def validate_usage(response, pins, task):
    if (
        json.dumps(response.get("pins"), sort_keys=True) != json.dumps(pins, sort_keys=True)
        or response.get("isolation_confirmed") is not True
    ):
        raise ValueError("agent identity mismatch")
    usage = response.get("usage")
    check_vector(usage)
    tool_nanousd = response.get("tool_nanousd")
    corrections = response.get("corrections")
    if any(type(n) is not int or n < 0 for n in (tool_nanousd, corrections)):
        raise ValueError("invalid tool charges or corrections")
    tokens = sum(usage.values())
    estimated = sum(usage[k] * task[TARIFF][k] for k in KEYS)
    return {
        "usage": usage,
        "tokens": tokens,
        "tool_nanousd": tool_nanousd,
        "estimated_token_nanousd": estimated,
        "corrections": corrections,
    }


def verify_result(response, pins):
    if (
        json.dumps(response.get("pins"), sort_keys=True) != json.dumps(pins, sort_keys=True)
        or response.get("verdict") not in VERDICTS
    ):
        raise ValueError("verifier identity or verdict mismatch")
    recall = response.get("required_evidence_recall")
    if recall is not None and (type(recall) not in (int, float) or not 0 <= recall <= 1):
        raise ValueError("invalid required-evidence recall")
    return {"verdict": response["verdict"], "required_evidence_recall": recall}


def attempt(task, arm, config, snapshot, agent, verifier, root, deadline):
    invocation = uuid.uuid4().hex
    isolated = root / invocation
    isolated.mkdir()
    workspace = isolated / "workspace"
    row = {key: task[key] for key in PINS}
    row.update(verdict="unknown", invocation_id=invocation, cache_namespace=invocation)
    began = time.monotonic()
    try:
        shutil.copytree(snapshot, workspace, symlinks=True)
        if snapshot_digest(workspace, config["max_snapshot_bytes"]) != config["snapshot_sha256"]:
            return row | {"reason": "snapshot_changed"}, "snapshot_changed"
        common = {
            "task_id": task["id"],
            "revision": task["revision"],
            "seed": task["seed"],
            "budget": task["budget"],
            "invocation_id": invocation,
        }
        pins = common | {
            "arm": arm,
            "model": config["model"],
            "tools": config["tools"],
            "cache_namespace": invocation,
            "adapter": config["agent_sha256"],
        }
        agent_dir = isolated / "agent"
        agent_dir.mkdir()
        timeout = min(config["attempt_seconds"], deadline - time.monotonic())
        if timeout <= 0:
            return row | {"reason": "wall_cap"}, "wall_cap"
        response, latency, reason = invoke(
            agent,
            {"pins": pins, "prompt": task["prompt"]},
            workspace,
            agent_dir,
            config,
            timeout,
        )
        row["latency_ms"] = latency
        if reason:
            return row | {"reason": reason}, "unknown_usage"
        try:
            row.update(validate_usage(response, pins, task))
        except ValueError:
            return row | {"reason": "invalid_agent_accounting"}, "unknown_usage"
        if row["tokens"] > task["budget"] or row["tool_nanousd"] != 0:
            return row | {"reason": "attempt_budget_exceeded"}, "attempt_budget_exceeded"
        verifier_pins = common | {"verifier": task["verifier"]}
        verifier_dir = isolated / "verifier"
        verifier_dir.mkdir()
        timeout = min(
            config["attempt_seconds"] - (time.monotonic() - began),
            deadline - time.monotonic(),
        )
        if timeout <= 0:
            return row | {"reason": "verifier_not_admitted"}, "wall_cap"
        response, latency, reason = invoke(
            verifier,
            {"pins": verifier_pins, "prompt": task["prompt"]},
            workspace,
            verifier_dir,
            config,
            timeout,
        )
        row["verifier_latency_ms"] = latency
        if reason:
            return row | {"reason": reason}, None
        try:
            row.update(verify_result(response, verifier_pins))
        except ValueError:
            return row | {"reason": "invalid_verifier_response"}, None
        if row["verdict"] == "unknown":
            row["reason"] = "verifier_unknown"
        return row, None
    except (OSError, ValueError):
        return row | {"reason": "attempt_setup_or_transport_failure"}, "unknown_usage"
    finally:
        shutil.rmtree(isolated)
