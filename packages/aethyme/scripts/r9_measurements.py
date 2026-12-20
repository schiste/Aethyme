"""Reconcile bounded, digest-checked R9 measurement exports with their manifest."""
from __future__ import annotations

import json


def measurement(matrix_digest, identities, subject, record):
    """Use public artifact identities only. Exclude the circular file reference."""
    return {
        "schema": "aethyme.knowledge.r9-measurement/v1",
        "matrix_sha256": matrix_digest,
        "releases": {
            name: value.get("artifact_sha256") for name, value in identities.items()
            if isinstance(value, dict)
        },
        "subject": subject,
        "metrics": {key: value for key, value in record.items() if key != "evidence"},
    }


def unique_keys(items):
    result = dict(items)
    if len(result) != len(items):
        raise ValueError("duplicate key")
    return result


def matches(raw, expected):
    # Compare JSON types too. Python equality equates false, 0 and 0.0.
    try:
        actual = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_keys)
        return json.dumps(actual, sort_keys=True, allow_nan=False) == json.dumps(
            expected, sort_keys=True, allow_nan=False
        )
    except (ValueError, RecursionError, OverflowError):
        return False


def check_sequence(observations, timestamp, errors):
    seen = set()
    previous_end = None
    for cohort, observation in observations:
        window = observation.get("window_id")
        start = timestamp(observation.get("started_at"))
        end = timestamp(observation.get("ended_at"))
        if not isinstance(window, str) or start is None or end is None:
            continue  # Malformed windows already block the individual row.
        if window in seen or (previous_end is not None and start < previous_end):
            errors.append(f"cohort {cohort}: reused or out-of-order observation window")
        seen.add(window)
        previous_end = end
