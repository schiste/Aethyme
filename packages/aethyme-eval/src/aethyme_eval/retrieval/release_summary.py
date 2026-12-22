"""Summarize six package/cohort records using the existing read-only R9 verifier."""

import argparse
import json
import subprocess
import sys
from pathlib import Path

from .release_pairs import APPROVED_MATRIX_SHA256, load, unique_keys

PACKAGES = ("aethyme", "chau7")
COHORTS = ("discovery_only", "advisory", "governed")


def summarize(evidence, validator, matrix_digest):
    if (
        matrix_digest != APPROVED_MATRIX_SHA256
        or validator.get("schema") != "aethyme.knowledge.r9-acceptance-check/v1"
        or validator.get("matrix_sha256") != matrix_digest
        or type(validator.get("ready_for_operator_review")) is not bool
        or validator.get("default_enabled") is not False
        or validator.get("rollout_performed") is not False
        or not isinstance(validator.get("errors"), list)
        or any(not isinstance(error, str) for error in validator["errors"])
        or validator["ready_for_operator_review"] != (not validator["errors"])
    ):
        raise ValueError("invalid or mismatched R9 verifier result")
    errors = validator["errors"]
    rows = evidence.get("cohort_evidence")
    rows = rows if isinstance(rows, list) else []
    output = []
    for package in PACKAGES:
        for cohort in COHORTS:
            matches = [
                (index, row)
                for index, row in enumerate(rows)
                if isinstance(row, dict)
                and row.get("package") == package
                and row.get("cohort") == cohort
            ]
            other = [
                row
                for row in rows
                if isinstance(row, dict)
                and row.get("package") in PACKAGES
                and row.get("package") != package
                and row.get("cohort") == cohort
            ]
            row = matches[0][1] if len(matches) == 1 else {}
            obs = row.get("observation")
            obs = obs if isinstance(obs, dict) else {}
            counterpart = other[0].get("observation") if len(other) == 1 else None
            window_match = isinstance(counterpart, dict) and all(
                isinstance(obs.get(key), str) and obs[key] and obs[key] == counterpart.get(key)
                for key in ("window_id", "started_at", "ended_at")
            )
            # The verifier qualifies artifact errors with a suffix before
            # the colon, e.g. "cohort record 0 comparison: ...". Require a
            # delimiter so index 1 cannot collect errors for index 10.
            scopes = [f"cohort record {index}" for index, _ in matches]
            scopes.extend((f"cohort {cohort}", f"package {package}"))
            prefixes = tuple(prefix + sep for prefix in scopes for sep in (":", " "))
            relevant = [error for error in errors if error.startswith(prefixes)]
            complete = len(matches) == 1 and window_match and not relevant
            output.append(
                {
                    "package": package,
                    "cohort": cohort,
                    "row_count": len(matches),
                    "matched_window": bool(window_match),
                    "paired_samples": obs.get("paired_samples"),
                    "actual_sessions": obs.get("actual_sessions"),
                    "full_windows": obs.get("full_windows"),
                    "required_case_coverage_ppm": obs.get("required_case_coverage_ppm"),
                    "required_case_unknown_count": obs.get("required_case_unknown_count"),
                    "row_level_checks_passed": complete,
                    "row_level_errors": len(relevant),
                    "row_error_scopes": sorted({error.partition(":")[0] for error in relevant}),
                }
            )
    return {
        "schema": "r9-cohort-completeness/v1",
        "matrix_sha256": matrix_digest,
        "rows": output,
        "ready_for_operator_review": validator["ready_for_operator_review"],
        "validator": validator,
        "promotion_authorized": False,
        "default_enabled": False,
        "rollout_performed": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("matrix", "evidence", "evidence-root", "verifier"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    args = parser.parse_args()
    _, matrix_digest = load(args.matrix)
    evidence, evidence_digest = load(args.evidence)
    proc = subprocess.run(
        [
            sys.executable,
            "-B",
            str(args.verifier.resolve()),
            "--matrix",
            str(args.matrix.resolve()),
            "--evidence",
            str(args.evidence.resolve()),
            "--evidence-root",
            str(args.evidence_root.absolute()),
        ],
        capture_output=True,
        timeout=30,
        check=False,
    )
    if proc.returncode not in (0, 2):
        raise ValueError("R9 verifier failed unexpectedly")
    validator = json.loads(proc.stdout, object_pairs_hook=unique_keys)
    if validator.get("ready_for_operator_review") != (proc.returncode == 0):
        raise ValueError("unexpected verifier exit status")
    if load(args.evidence)[1] != evidence_digest or load(args.matrix)[1] != matrix_digest:
        raise ValueError("R9 input changed during verification")
    result = summarize(evidence, validator, matrix_digest)
    result["evidence_sha256"] = evidence_digest
    print(json.dumps(result, sort_keys=True, allow_nan=False))
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
