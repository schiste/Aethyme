"""Reproducible development-only task-group selection and independent random audits."""

import hashlib
from collections import defaultdict


def inventory(rows):
    groups = {}
    for row in rows:
        group = row["id"]
        if (
            not group
            or group in groups
            or row["split"] != "development"
            or not row["workflow"]
            or type(row["previous_failure"]) is not bool
            or type(row["targeted_dispute"]) is not bool
            or not isinstance(row["slices"], list)
            or not all(isinstance(s, str) and s for s in row["slices"])
        ):
            raise ValueError("invalid or non-development task-group inventory")
        groups[group] = row
    if not groups:
        raise ValueError("empty task-group inventory")
    return groups


def order(seed, domain, group):
    return hashlib.sha256(f"{seed}:{domain}:{group}".encode()).hexdigest(), group


def select(groups, budget, seed):
    if not 1 <= budget <= len(groups):
        raise ValueError("invalid shortcut budget")
    workflows = defaultdict(list)
    for group, row in groups.items():
        workflows[row["workflow"]].append(group)
    for members in workflows.values():
        members.sort(
            key=lambda group: (
                not groups[group]["previous_failure"],
                order(seed, "workflow", group),
            )
        )
    chosen = []
    for position in range(max(map(len, workflows.values()))):
        for workflow in sorted(workflows, key=lambda name: order(seed, "stratum", name)):
            members = workflows[workflow]
            if position < len(members):
                chosen.append(members[position])
                if len(chosen) == budget:
                    return chosen
    return chosen


def random_audit(groups, results, size, seed):
    if size < 1:
        raise ValueError("audit size must be positive")
    strata = defaultdict(list)
    for group, result in results.items():
        if result["judge_success"] is not None:
            strata[(groups[group]["workflow"], result["judge_success"])].append(group)
    chosen = []
    for (workflow, success), members in sorted(strata.items()):
        domain = f"random-audit:{workflow}:{success}"
        chosen.extend(sorted(members, key=lambda group: order(seed, domain, group))[:size])
    return sorted(chosen)
