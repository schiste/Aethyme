"""Validate the outcome-blind registration and grouped case inventory."""

import hashlib
import re
from collections import Counter, defaultdict

SPLITS = {"development", "heldout", "operator"}
DENOMINATORS = {"all", "positive", "negative"}


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def validate_registration(registration, manifest, manifest_bytes, source_bytes):
    if (
        registration["manifest_sha256"] != digest(manifest_bytes)
        or registration["source_manifest_sha256"] != digest(source_bytes)
        or manifest["source_manifest_sha256"] != registration["source_manifest_sha256"]
        or manifest["revision"] != registration["revision"]
        or not re.fullmatch(r"[a-f0-9]{40}", registration["revision"])
        or manifest["playground"] != registration["playground"]
        or registration["selection_rule"] != "first_matching_reserve_by_id"
    ):
        raise ValueError("registration pin mismatch")
    if len(set(registration["categories"])) != len(registration["categories"]):
        raise ValueError("duplicate registered category")
    if not registration["categories"] or not registration["required_slices"]:
        raise ValueError("registration requires categories and applicable slices")
    slices = [(s["split"], s["slice"], s["denominator"]) for s in registration["required_slices"]]
    if len(slices) != len(set(slices)) or any(
        split not in SPLITS or denominator not in DENOMINATORS or not name
        for split, name, denominator in slices
    ):
        raise ValueError("invalid or duplicate applicable slice")


def inventory(manifest, categories):
    cases = {}
    groups = {}
    reserve_groups = defaultdict(set)
    partitions = defaultdict(list)
    for case in manifest["cases"]:
        case_id, group_id = case["id"], case["group"]
        category, split = case["category"], case["split"]
        slices = case["slices"]
        if (
            not case_id
            or not group_id
            or not case["author"]
            or case_id in cases
            or category not in categories
            or split not in SPLITS
            or not isinstance(slices, list)
            or not all(isinstance(s, str) and s for s in slices)
            or len(slices) != len(set(slices))
            or type(case["reserve"]) is not bool
            or type(case["eligible"]) is not bool
            or case["eligible"] == bool(case["exclusion_reason"])
        ):
            raise ValueError("invalid case inventory")
        partition = (split, category, tuple(sorted(slices)))
        key = (partition, case["reserve"])
        if group_id in groups and groups[group_id] != key:
            raise ValueError("task group crosses split, stratum or reserve population")
        groups[group_id] = key
        cases[case_id] = case
        partitions[partition].append(case)
        if case["reserve"]:
            reserve_groups[category].add(group_id)
    selected = {}
    excluded = Counter()
    for rows in partitions.values():
        by_group = defaultdict(list)
        for case in sorted(rows, key=lambda row: row["id"]):
            by_group[case["group"]].append(case)
        reserves = []
        replacements = 0
        for members in by_group.values():
            first = next((case for case in members if case["eligible"]), None)
            if members[0]["reserve"]:
                if first is not None:
                    reserves.append(first)
            elif first is None:
                replacements += 1
            else:
                selected[first["id"]] = first
        for case in sorted(reserves, key=lambda row: row["id"])[:replacements]:
            selected[case["id"]] = case
    for case_id, case in cases.items():
        if case_id not in selected:
            reason = "ineligible" if not case["eligible"] else "reserve_or_repeat"
            excluded[reason] += 1
    return cases, selected, excluded, {c: len(reserve_groups[c]) for c in categories}
