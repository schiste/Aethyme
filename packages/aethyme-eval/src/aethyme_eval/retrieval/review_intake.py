"""Import completed private reviewer CSVs into the independent review gate."""

import argparse
import csv
import json
import os
from pathlib import Path

from .review_gate_labels import normalize, resolve_labels
from .review_gate_packet import worksheet
from .review_gate_schema import inventory
from .review_intake_csv import read_worksheet, required_text, unique_object


def validate_people(cases, reviewer_a, reviewer_b, adjudicator, operator):
    authors = {required_text(case["author"]) for case in cases.values()}
    people = [required_text(person) for person in (reviewer_a, reviewer_b, operator)]
    if adjudicator is not None:
        people.append(required_text(adjudicator))
    if len(people) != len(set(people)) or authors.intersection(people):
        raise ValueError("author, reviewer, adjudicator and operator must be independent")


def intake(
    registration,
    manifest,
    questions,
    source,
    sheets,
    *,
    reviewer_a,
    reviewer_b,
    adjudicator,
    operator,
):
    reg, man, _ = [
        json.loads(raw, object_pairs_hook=unique_object)
        for raw in (registration, manifest, questions)
    ]
    packet = worksheet(registration, manifest, questions, source)
    cases, _, _, _ = inventory(man, reg["categories"])
    validate_people(cases, reviewer_a, reviewer_b, adjudicator, operator)
    prompts = {task["id"]: task["question"] for task in packet["tasks"]}
    revision = reg["revision"]
    first, second, decisions = (read_worksheet(raw, cases, prompts, revision) for raw in sheets)
    if set(first) != set(cases) or set(second) != set(cases):
        raise ValueError("each reviewer must cover the entire registered inventory")
    disputes = {
        case_id
        for case_id in cases
        if normalize(first[case_id], revision) != normalize(second[case_id], revision)
    }
    if set(decisions) != disputes or (disputes and not adjudicator):
        raise ValueError("adjudication must cover precisely the disputed cases")
    labels = []
    for case_id in sorted(cases):
        label = {
            "id": case_id,
            "reviews": [
                {"reviewer": name, "blinded": True, "judgment": rows[case_id]}
                for name, rows in ((reviewer_a, first), (reviewer_b, second))
            ],
        }
        if case_id in disputes:
            label["adjudication"] = {
                "reviewer": adjudicator,
                "blinded": True,
                "judgment": decisions[case_id],
            }
        labels.append(label)
    resolved, _, _ = resolve_labels(labels, cases, revision)
    if any(resolved[case_id] is None for case_id, case in cases.items() if case["eligible"]):
        raise ValueError("eligible case has no resolved judgment")
    return labels


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in (
        "registration",
        "manifest",
        "questions",
        "source_manifest",
        "sheet_a",
        "sheet_b",
        "adjudication",
    ):
        parser.add_argument(name, type=Path)
    for person in ("reviewer-a", "reviewer-b", "operator"):
        parser.add_argument(f"--{person}", required=True)
    parser.add_argument("--adjudicator")
    parser.add_argument(
        "--attest-independent-blind-review",
        action="store_true",
        required=True,
        help="operator confirmation of actual independent blinded human review",
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        paths = (args.sheet_a, args.sheet_b, args.adjudication)
        if any(left.samefile(right) for i, left in enumerate(paths) for right in paths[i + 1 :]):
            raise ValueError("worksheet files must be separate")
        labels = intake(
            *(
                path.read_bytes()
                for path in (args.registration, args.manifest, args.questions, args.source_manifest)
            ),
            [path.read_bytes() for path in paths],
            reviewer_a=args.reviewer_a,
            reviewer_b=args.reviewer_b,
            adjudicator=args.adjudicator,
            operator=args.operator,
        )
        data = (
            json.dumps(labels, indent=2, sort_keys=True, ensure_ascii=False, allow_nan=False) + "\n"
        ).encode("utf-8")
        with os.fdopen(
            os.open(args.output, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb"
        ) as output:
            output.write(data)
    except (ValueError, KeyError, TypeError, OSError, csv.Error, AttributeError, IndexError):
        parser.exit(2, "invalid review intake, incomplete evidence or output collision\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
