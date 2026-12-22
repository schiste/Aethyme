"""Generate an ungraded worksheet before candidate output exists, inside evaluator custody."""

import argparse
import json
from pathlib import Path

from .review_gate_schema import digest, inventory, validate_registration


def worksheet(registration_bytes, manifest_bytes, questions_bytes, source_bytes):
    registration, manifest, questions = map(
        json.loads, (registration_bytes, manifest_bytes, questions_bytes)
    )
    validate_registration(registration, manifest, manifest_bytes, source_bytes)
    if registration["questions_sha256"] != digest(questions_bytes):
        raise ValueError("question inventory pin mismatch")
    cases, _, _, _ = inventory(manifest, registration["categories"])
    prompts = {}
    seen = set()
    for row in questions:
        case_id, question = row["id"], row["question"]
        if (
            set(row) != {"id", "question"}
            or case_id not in cases
            or case_id in prompts
            or not isinstance(question, str)
            or not question.strip()
        ):
            raise ValueError("invalid or duplicate review question row")
        key = question.strip().casefold()
        if key in seen:
            raise ValueError("duplicate review question")
        seen.add(key)
        prompts[case_id] = question
    if set(prompts) != set(cases):
        raise ValueError("question sheet does not cover the frozen inventory")
    return {
        "registration_sha256": digest(registration_bytes),
        "manifest_sha256": digest(manifest_bytes),
        "questions_sha256": digest(questions_bytes),
        "playground": registration["playground"],
        "revision": registration["revision"],
        "status": "awaiting_blind_review",
        "release_authorized": False,
        "tasks": [
            {"id": case_id, "question": question, "judgment": None}
            for case_id, question in sorted(prompts.items())
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("registration", "manifest", "questions"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--source-manifest", required=True, type=Path)
    args = parser.parse_args()
    try:
        packet = worksheet(
            *(
                getattr(args, name).read_bytes()
                for name in ("registration", "manifest", "questions", "source_manifest")
            )
        )
    except (ValueError, KeyError, TypeError, OSError):
        parser.exit(2, "invalid registered review packet inputs\n")
    print(json.dumps(packet, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
