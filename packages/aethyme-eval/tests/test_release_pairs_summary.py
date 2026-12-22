from aethyme_eval.retrieval.release_pairs import APPROVED_MATRIX_SHA256
from aethyme_eval.retrieval.release_summary import summarize


def test_missing_rows_cannot_authorize():
    validated = {
        "schema": "aethyme.knowledge.r9-acceptance-check/v1",
        "matrix_sha256": APPROVED_MATRIX_SHA256,
        "ready_for_operator_review": False,
        "default_enabled": False,
        "rollout_performed": False,
        "errors": ["missing cohorts"],
    }
    summary = summarize({}, validated, APPROVED_MATRIX_SHA256)
    assert len(summary["rows"]) == 6
    assert not any(row["row_level_checks_passed"] for row in summary["rows"])
    assert not summary["ready_for_operator_review"]
    assert not summary["promotion_authorized"]


def test_artifact_errors_apply_to_their_cohort_even_with_matching_windows():
    obs = {"window_id": "w", "started_at": "a", "ended_at": "b"}
    evidence = {
        "cohort_evidence": [
            {"package": package, "cohort": "discovery_only", "observation": obs}
            for package in ("aethyme", "chau7")
        ]
    }
    errors = [
        "cohort record 0 comparison: missing",
        "cohort record 0 resource profile: missing",
        "cohort record 0 rollback: missing",
        "cohort record 0 stop review: missing",
        "cohort record 0 promotion: missing",
        "package aethyme identity: missing",
        "cohort record 10: unrelated",
    ]
    validated = {
        "schema": "aethyme.knowledge.r9-acceptance-check/v1",
        "matrix_sha256": APPROVED_MATRIX_SHA256,
        "ready_for_operator_review": False,
        "default_enabled": False,
        "rollout_performed": False,
        "errors": errors,
    }
    report = summarize(evidence, validated, APPROVED_MATRIX_SHA256)
    left, right = [r for r in report["rows"] if r["cohort"] == "discovery_only"]
    assert left["row_level_errors"] == 6 and not left["row_level_checks_passed"]
    assert "package aethyme identity" in left["row_error_scopes"]
    assert right["row_level_checks_passed"] and not report["promotion_authorized"]
