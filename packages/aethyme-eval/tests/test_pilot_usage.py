"""Public synthetic host export tests for offline usage reconciliation."""

import copy
import hashlib
import json
import subprocess
import sys

import pytest

from aethyme_eval.retrieval.pilot_usage import reconcile
from aethyme_eval.retrieval.pilot_usage_schema import INVENTORY_SCHEMA, OBSERVED_SCHEMA


def inputs():
    invocations = []
    observed = []
    for arm in ("off", "links"):
        pins = {
            "task_id": "sample",
            "revision": "revision",
            "seed": 1,
            "budget": 100,
            "invocation_id": arm,
            "arm": arm,
            "model": "pilot-model",
            "tools": "none",
            "cache_namespace": arm,
            "adapter": "a" * 64,
        }
        turns = [
            {"turn_id": f"{arm}-{i}", "provider": "fixture", "model": "fixture-model"}
            for i in range(2)
        ]
        invocations.append(
            {
                "pins": pins,
                "nanousd_per_token": {
                    "uncached_input": 5,
                    "cached_input": 2,
                    "output": 7,
                },
                "turns": turns,
            }
        )
        for i, turn in enumerate(turns):
            observed.append(
                turn
                | {
                    "pins": copy.deepcopy(pins),
                    "input_tokens": 10,
                    "cached_input_tokens": 4,
                    "output_tokens": 3,
                    "actual_provider_nanousd": 13 if i == 0 else None,
                    "actual_tool_nanousd": 0,
                }
            )
    return (
        json.dumps({"schema": INVENTORY_SCHEMA, "invocations": invocations}).encode(),
        {"schema": OBSERVED_SCHEMA, "turns": observed},
    )


def test_disjoint_totals_and_unknown_actual_cost(tmp_path):
    inventory, observed = inputs()
    observed["turns"].reverse()
    digest = hashlib.sha256(inventory).hexdigest()
    raw = json.dumps(observed).encode()
    report = reconcile(inventory, raw, digest)
    assert report["inventory_sha256"] == digest
    assert report["invocations"]["off"]["usage"] == {
        "uncached_input": 12,
        "cached_input": 8,
        "output": 6,
    }
    assert report["invocations"]["off"]["tokens"] == 26
    accounting = report["accounting"]
    assert accounting["total_usage_complete"]
    assert accounting["total_tokens"] == 52
    assert accounting["estimated_token_nanousd"] == 236
    assert accounting["known_actual_provider_nanousd"] == 26
    assert accounting["turns_with_known_actual_provider_nanousd"] == 2
    assert accounting["actual_provider_nanousd"] is None
    assert accounting["actual_tool_nanousd"] == 0
    inventory_path, observed_path = (
        tmp_path / "inventory.json",
        tmp_path / "observed.json",
    )
    inventory_path.write_bytes(inventory)
    observed_path.write_bytes(raw)
    command = [
        sys.executable,
        "-B",
        "-m",
        "aethyme_eval.retrieval.pilot_usage",
        str(inventory_path),
        str(observed_path),
        "--inventory-sha256",
        digest,
    ]
    completed = subprocess.run(command, capture_output=True, check=True)
    assert json.loads(completed.stdout) == report
    observed_path.write_text(json.dumps(observed | {"turns": []}))
    incomplete = subprocess.run(command, capture_output=True, check=False)
    assert incomplete.returncode == 1
    assert json.loads(incomplete.stdout)["accounting"]["total_tokens"] is None


@pytest.mark.parametrize("change", ["missing", "duplicate", "mismatch", "extra", "cross"])
def test_failed_reconciliation_keeps_totals_unknown(change):
    inventory, observed = inputs()
    records = observed["turns"]
    if change == "missing":
        records.pop(0)
    elif change == "duplicate":
        records.append(copy.deepcopy(records[0]))
    elif change == "mismatch":
        records[0]["provider"] = "other"
    elif change == "cross":
        records[0]["pins"] = copy.deepcopy(records[2]["pins"])
    else:
        records.append(records[0] | {"turn_id": "off-extra"})
    result = reconcile(
        inventory, json.dumps(observed).encode(), hashlib.sha256(inventory).hexdigest()
    )
    assert result["invocations"]["off"]["usage"] is None
    accounting = result["accounting"]
    assert accounting["invocations_with_unknown_usage"] == (2 if change == "cross" else 1)
    assert accounting["known_tokens"] == (0 if change == "cross" else 26)
    assert accounting["total_tokens"] is None
    assert accounting["estimated_token_nanousd"] is None
    assert accounting["actual_tool_nanousd"] is None
    assert not accounting["total_usage_complete"]


@pytest.mark.parametrize(
    "change",
    ["digest", "boolean", "cached", "private", "duplicate_key", "duplicate_turn"],
)
def test_invalid_packets_fail_closed(change):
    inventory, observed = inputs()
    digest = hashlib.sha256(inventory).hexdigest()
    if change == "digest":
        digest = "0" * 64
    elif change == "boolean":
        observed["turns"][0]["pins"]["seed"] = True
    elif change == "cached":
        observed["turns"][0]["cached_input_tokens"] = 11
    elif change == "private":
        observed["turns"][0]["prompt"] = "unexpected content"
    elif change == "duplicate_turn":
        parsed = json.loads(inventory)
        parsed["invocations"][1]["turns"][0] = parsed["invocations"][0]["turns"][0]
        inventory = json.dumps(parsed).encode()
        digest = hashlib.sha256(inventory).hexdigest()
    raw = json.dumps(observed).encode()
    if change == "duplicate_key":
        raw = raw.replace(b'"input_tokens": 10', b'"input_tokens": 99, "input_tokens": 10')
    with pytest.raises(ValueError):
        reconcile(inventory, raw, digest)
