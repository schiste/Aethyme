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
