"""Validate the independently frozen population and actual group-level pair measurements."""

import math
import re

LABEL = re.compile(r"[A-Za-z0-9_-]{1,80}")
METRICS = ("success", "recall", "latency_ms", "tokens", "cost", "duration_ms")
RESOURCES = ("cpu", "memory", "disk", "io")


def number(value):
    return type(value) in (float, int) and math.isfinite(value) and value >= 0


def inventory_rows(inventory, matrix_digest):
    if (
        set(inventory)
        != {"schema", "matrix_sha256", "seed", "slices", "groups", "resource_ceilings"}
        or inventory["schema"] != "r9-pair-inventory/v1"
        or inventory["matrix_sha256"] != matrix_digest
        or type(inventory["seed"]) is not int
        or not 0 <= inventory["seed"] < 2**32
    ):
        raise ValueError("invalid inventory or matrix pin")
    slices, groups, ceilings = (
        inventory["slices"],
        inventory["groups"],
        inventory["resource_ceilings"],
    )
    if (
        not isinstance(slices, dict)
        or not 1 <= len(slices) <= 32
        or "all" not in slices
        or not isinstance(groups, list)
        or not 1 <= len(groups) <= 2000
        or not isinstance(ceilings, dict)
        or set(ceilings) != set(RESOURCES)
        or any(not number(value) or value == 0 for value in ceilings.values())
    ):
        raise ValueError("invalid frozen inventory bounds or ceilings")
    for label, strata in slices.items():
        if (
            not LABEL.fullmatch(label)
            or not isinstance(strata, list)
            or not strata
            or any(not isinstance(s, str) or not LABEL.fullmatch(s) for s in strata)
            or len(set(strata)) != len(strata)
        ):
            raise ValueError("invalid declared slice or stratum")
    by_group = {}
    observed = {label: set() for label in slices}
    for group in groups:
        if (
            not isinstance(group, dict)
            or set(group) != {"group_id", "stratum", "slices", "recall_applicable"}
            or not isinstance(group["group_id"], str)
            or not LABEL.fullmatch(group["group_id"])
            or group["group_id"] in by_group
            or type(group["recall_applicable"]) is not bool
            or not isinstance(group["slices"], list)
            or "all" not in group["slices"]
            or any(s not in slices for s in group["slices"])
            or len(set(group["slices"])) != len(group["slices"])
            or not isinstance(group["stratum"], str)
            or not LABEL.fullmatch(group["stratum"])
        ):
            raise ValueError("invalid or duplicate independent group")
        for label in group["slices"]:
            observed[label].add(group["stratum"])
        by_group[group["group_id"]] = group
    if any(set(strata) != observed[label] for label, strata in slices.items()):
        raise ValueError("declared slice/stratum inventory differs from frozen groups")
    if sum(len(g["slices"]) for g in groups) > 6000:
        raise ValueError("too many group/slice memberships")
    return by_group


def pair_rows(pairs, inventory_digest, groups):
    if (
        set(pairs) != {"schema", "inventory_sha256", "rows", "resource_peaks"}
        or pairs["schema"] != "r9-pair-observations/v1"
        or pairs["inventory_sha256"] != inventory_digest
        or not isinstance(pairs["rows"], list)
        or len(pairs["rows"]) > len(groups)
        or not isinstance(pairs["resource_peaks"], dict)
        or set(pairs["resource_peaks"]) != set(RESOURCES)
        or any(
            value is not None and not number(value) for value in pairs["resource_peaks"].values()
        )
    ):
        raise ValueError("invalid observations or inventory pin")
    by_group = {}
    for pair in pairs["rows"]:
        if (
            not isinstance(pair, dict)
            or set(pair) != {"group_id", "baseline", "candidate"}
            or not isinstance(pair["group_id"], str)
            or pair["group_id"] not in groups
            or pair["group_id"] in by_group
        ):
            raise ValueError("unexpected or repeated independent group")
        group = groups[pair["group_id"]]
        for arm in (pair["baseline"], pair["candidate"]):
            if arm is None:
                continue
            if not isinstance(arm, dict) or set(arm) != set(METRICS):
                raise ValueError("invalid paired measurement fields")
            for metric, value in arm.items():
                if value is None:
                    continue
                if (
                    not number(value)
                    or (metric == "success" and value not in (0, 1))
                    or (metric == "recall" and (value > 1 or not group["recall_applicable"]))
                    or (metric == "tokens" and type(value) is not int)
                ):
                    raise ValueError("invalid paired metric")
        by_group[pair["group_id"]] = pair
    return by_group
