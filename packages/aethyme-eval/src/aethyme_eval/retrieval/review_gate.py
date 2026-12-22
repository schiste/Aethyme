"""Check independent review eligibility without exporting any case-level labels."""

import argparse
import json
from pathlib import Path

from .review_gate_labels import resolve_labels
from .review_gate_schema import digest, inventory, validate_registration


def summarize_slices(required, selected, resolved, agreements):
    rows = []
    for requirement in required:
        split, name, denominator = (
            requirement["split"],
            requirement["slice"],
            requirement["denominator"],
        )
        cases = [
            case
            for case in selected.values()
            if case["split"] == split
            and (name in {"all", case["category"]} or name in case["slices"])
        ]
        known = [case for case in cases if resolved.get(case["id"]) is not None]
        eligible = [
            case
            for case in known
            if denominator == "all" or resolved[case["id"]]["answerability"] == denominator
        ]
        reviewed = [case for case in cases if case["id"] in agreements]
        rows.append(
            {
                **requirement,
                "eligible_independent_groups": len(eligible),
                "unknown_groups": len(cases) - len(known),
                "two_reviews": len(reviewed),
                "initial_agreement": sum(agreements[case["id"]] for case in reviewed),
                "excluded_other_denominator": len(known) - len(eligible),
                "sufficient": len(eligible) >= 30 and len(known) == len(cases),
            }
        )
    return rows


def check(registration_bytes, manifest_bytes, labels_bytes, freeze_bytes, source_bytes):
    registration, manifest, labels, freeze = map(
        json.loads, (registration_bytes, manifest_bytes, labels_bytes, freeze_bytes)
    )
    validate_registration(registration, manifest, manifest_bytes, source_bytes)
    cases, selected, exclusions, reserves = inventory(manifest, registration["categories"])
    resolved, agreements, reviewers = resolve_labels(labels, cases, registration["revision"])
    pins = {
        "registration_sha256": digest(registration_bytes),
        "manifest_sha256": digest(manifest_bytes),
        "labels_sha256": digest(labels_bytes),
    }
    if any(freeze.get(key) != value for key, value in pins.items()):
        raise ValueError("label freeze pin mismatch")
    signoff = (
        freeze.get("decision") == "signed_off"
        and bool(freeze.get("external_attestation_reference"))
        and bool(freeze.get("operator"))
        and freeze["operator"] not in reviewers | {case["author"] for case in cases.values()}
    )
    rows = summarize_slices(registration["required_slices"], selected, resolved, agreements)
    permitted = (
        registration["playground"].startswith("Playground/")
        and registration["permitted_snapshot"] is True
        and bool(registration.get("permission_reference"))
    )
    reserve_ready = all(count >= 6 for count in reserves.values())
    unknown = sum(resolved.get(case_id) is None for case_id in selected)
    return {
        **pins,
        "release_authorized": False,
        "external_attestation_recorded": signoff,
        "permitted_playground_recorded": permitted,
        "eligible_for_independent_comparison": bool(
            signoff
            and permitted
            and reserve_ready
            and not unknown
            and all(row["sufficient"] for row in rows)
        ),
        "reserve_groups_by_category": reserves,
        "reserve_ready": reserve_ready,
        "selected_independent_groups": len(selected),
        "unknown_selected_groups": unknown,
        "exclusions": dict(exclusions),
        "slices": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("registration", "manifest", "labels", "freeze"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--source-manifest", required=True, type=Path)
    args = parser.parse_args()
    try:
        report = check(
            *(
                getattr(args, name).read_bytes()
                for name in ("registration", "manifest", "labels", "freeze", "source_manifest")
            )
        )
    except (ValueError, KeyError, TypeError, OSError):
        parser.exit(2, "invalid review evidence or pins\n")
    print(json.dumps(report, sort_keys=True, indent=2))
    return 0 if report["eligible_for_independent_comparison"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
