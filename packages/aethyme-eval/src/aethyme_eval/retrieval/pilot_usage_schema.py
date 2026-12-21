"""Strict, allowlisted host usage export schemas for an offline pilot."""

import json
import re

from .evidence_cost import TARIFF, check_vector
from .evidence_trials import ARMS

INVENTORY_SCHEMA = "aethyme-pilot-usage-inventory/v1"
OBSERVED_SCHEMA = "aethyme-pilot-usage-observations/v1"
PIN_STRINGS = (
    "task_id",
    "revision",
    "invocation_id",
    "arm",
    "model",
    "tools",
    "cache_namespace",
    "adapter",
)
PIN_KEYS = set(PIN_STRINGS) | {"seed", "budget"}
TURN_KEYS = {"turn_id", "provider", "model"}
COUNTS = ("input_tokens", "cached_input_tokens", "output_tokens")
CHARGES = ("actual_provider_nanousd", "actual_tool_nanousd")
IDENTIFIER = re.compile(r"[a-zA-Z0-9._:/-]{1,256}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def check_pins(pins):
    if (
        not isinstance(pins, dict)
        or set(pins) != PIN_KEYS
        or any(
            not isinstance(pins[key], str) or not IDENTIFIER.fullmatch(pins[key])
            for key in PIN_STRINGS
        )
        or not re.fullmatch(r"[a-f0-9]{64}", pins["adapter"])
        or pins["arm"] not in ARMS
        or type(pins["seed"]) is not int
        or type(pins["budget"]) is not int
        or not 1 <= pins["budget"] <= 1_000_000
    ):
        raise ValueError("invalid invocation pins")


def parse_inventory(raw):
    packet = json.loads(raw, object_pairs_hook=unique_object)
    if (
        not isinstance(packet, dict)
        or set(packet) != {"schema", "invocations"}
        or packet["schema"] != INVENTORY_SCHEMA
        or not isinstance(packet["invocations"], list)
        or not 1 <= len(packet["invocations"]) <= 30
    ):
        raise ValueError("invalid invocation inventory")
    invocations = {}
    turns = set()
    namespaces = set()
    task_arms = set()
    prices = (
        packet["invocations"][0].get(TARIFF) if isinstance(packet["invocations"][0], dict) else None
    )
    for item in packet["invocations"]:
        if not isinstance(item, dict) or set(item) != {"pins", TARIFF, "turns"}:
            raise ValueError("invalid inventory invocation")
        pins = item["pins"]
        check_pins(pins)
        check_vector(item[TARIFF])
        ident, namespace = pins["invocation_id"], pins["cache_namespace"]
        task_arm = (pins["task_id"], pins["arm"])
        if (
            ident in invocations
            or namespace in namespaces
            or task_arm in task_arms
            or item[TARIFF] != prices
            or not isinstance(item["turns"], list)
            or not item["turns"]
        ):
            raise ValueError("invalid inventory identity or tariff")
        for turn in item["turns"]:
            if (
                not isinstance(turn, dict)
                or set(turn) != TURN_KEYS
                or any(
                    not isinstance(value, str) or not IDENTIFIER.fullmatch(value)
                    for value in turn.values()
                )
                or turn["turn_id"] in turns
            ):
                raise ValueError("invalid or duplicate expected turn")
            turns.add(turn["turn_id"])
        invocations[ident] = item
        namespaces.add(namespace)
        task_arms.add(task_arm)
    return invocations


def parse_observed(raw):
    packet = json.loads(raw, object_pairs_hook=unique_object)
    if (
        not isinstance(packet, dict)
        or set(packet) != {"schema", "turns"}
        or packet["schema"] != OBSERVED_SCHEMA
        or not isinstance(packet["turns"], list)
    ):
        raise ValueError("invalid observation packet")
    for row in packet["turns"]:
        if (
            not isinstance(row, dict)
            or set(row) != TURN_KEYS | {"pins"} | set(COUNTS) | set(CHARGES)
            or any(
                not isinstance(row[key], str) or not IDENTIFIER.fullmatch(row[key])
                for key in TURN_KEYS
            )
            or any(type(row[key]) is not int or not 0 <= row[key] < 2**63 for key in COUNTS)
            or row["cached_input_tokens"] > row["input_tokens"]
            or any(
                row[key] is not None and (type(row[key]) is not int or not 0 <= row[key] < 2**63)
                for key in CHARGES
            )
        ):
            raise ValueError("invalid usage observation")
        check_pins(row["pins"])
    return packet["turns"]
