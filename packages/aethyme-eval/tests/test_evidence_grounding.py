import hashlib
import json
import subprocess
import sys
from copy import deepcopy

import pytest

from aethyme_eval.retrieval.evidence_grounding import evaluate

REVISION = "a" * 40
HISTORICAL = "b" * 40
CLAIM = "The applicable rule requires two approvals."
OTHER = "An unrelated rule applies."
UNSUPPORTED = "A single approval is sufficient."
CLAIM_ID = hashlib.sha256(CLAIM.encode()).hexdigest()
OTHER_ID = hashlib.sha256(OTHER.encode()).hexdigest()
UNSUPPORTED_ID = hashlib.sha256(UNSUPPORTED.encode()).hexdigest()
SPAN = [REVISION, "policies/review.md", 2, 4]
SECOND = [REVISION, "policies/review.md", 9, 12]
ALTERNATIVE = [REVISION, "policies/process.md", 8, 20]
WRONG = [REVISION, "policies/other.md", 1, 2]
STALE = [HISTORICAL, *SPAN[1:]]
TASK = {
    "id": "private-task-identifier",
    "kind": "current",
    "revision": REVISION,
    "complete": True,
    "answers": [[CLAIM_ID]],
    "judgments": {
        CLAIM_ID: {"verdict": "supported", "support_sets": [[SPAN, SECOND], [ALTERNATIVE]]},
        OTHER_ID: {"verdict": "supported", "support_sets": [[WRONG]]},
        UNSUPPORTED_ID: {"verdict": "unsupported", "support_sets": []},
    },
}


@pytest.fixture
def artifacts():
    task = deepcopy(TASK)
    result = {
        "revision": REVISION,
        "abstain": False,
        "claims": [{"text": CLAIM, "citations": [SPAN, SECOND]}],
    }
    return task, result


@pytest.mark.parametrize(
    ("text", "citations", "expected"),
    [
        (CLAIM, [SPAN, SECOND], {"grounded": 1, "supported_claims": 1}),
        (CLAIM, [ALTERNATIVE], {"grounded": 1, "supported_claims": 1}),
        (CLAIM, [SPAN], {"failed": 1, "unsupported_claims": 1}),
        (CLAIM, [], {"failed": 1, "unsupported_claims": 1}),
        (CLAIM, [WRONG], {"failed": 1, "irrelevant_citations": 1}),
        (CLAIM, [STALE, SECOND], {"failed": 1, "stale_citations": 1}),
        (CLAIM, [ALTERNATIVE, WRONG], {"failed": 1, "irrelevant_citations": 1}),
        (UNSUPPORTED, [SPAN], {"failed": 1, "unsupported_claims": 1, "irrelevant_citations": 1}),
        (OTHER, [WRONG], {"failed": 1, "missing_required_answer": 1}),
        (
            "An unreviewed statement",
            [SPAN],
            {"failed": 1, "unknown_claims": 1, "unknown_citations": 1},
        ),
    ],
)
def test_claim_entailment_and_citations(artifacts, text, citations, expected):
    task, result = artifacts
    result["claims"] = [{"text": text, "citations": citations}]
    frozen = json.dumps({"independently_judged": True, "tasks": [task]}).encode()
    report = evaluate(
        frozen,
        {
            "freeze_sha256": hashlib.sha256(frozen).hexdigest(),
            "results": {task["id"]: result},
        },
    )
    for name, value in expected.items():
        assert report["all"][name] == value
        assert report["current"][name] == value
    assert (
        sum(report["all"][name] for name in ("grounded", "failed", "unknown", "correct_abstention"))
        == 1
    )
    assert report["historical"]["success_rate"] is None
    assert task["id"] not in json.dumps(report)
    assert text not in json.dumps(report)
    assert "policies/" not in json.dumps(report)


@pytest.mark.parametrize(
    ("kind", "complete", "abstain", "extra_claim", "expected"),
    [
        ("negative", True, True, False, "correct_abstention"),
        ("negative", False, True, False, "unknown"),
        ("negative", True, False, False, "failed"),
        ("negative", True, True, True, "failed"),
        ("current", False, False, False, "unknown"),
        ("current", True, False, True, "unknown"),
        ("historical", True, False, False, "grounded"),
        ("current", True, True, False, "failed"),
    ],
)
def test_history_negative_and_unknown(artifacts, kind, complete, abstain, extra_claim, expected):
    task, result = artifacts
    task["kind"] = kind
    task["complete"] = complete
    result["abstain"] = abstain
    if kind == "negative":
        task["answers"] = []
        result["claims"] = []
    if kind == "historical":
        task["revision"] = result["revision"] = HISTORICAL
        task["judgments"] = {
            CLAIM_ID: {"verdict": "supported", "support_sets": [[STALE]]},
        }
        result["claims"] = [{"text": CLAIM, "citations": [STALE]}]
    if extra_claim:
        result["claims"].append({"text": "An unreviewed statement", "citations": []})
    frozen = json.dumps({"independently_judged": True, "tasks": [task]}).encode()
    report = evaluate(
        frozen,
        {
            "freeze_sha256": hashlib.sha256(frozen).hexdigest(),
            "results": {task["id"]: result},
        },
    )
    assert report[kind][expected] == 1
    assert report[kind]["judged_task_coverage"] == (0 if expected == "unknown" else 1)
    if expected == "unknown":
        assert report[kind]["success_rate"] is None


def test_reject_invalid_bindings_and_cli(artifacts, tmp_path):
    task, result = artifacts
    freeze = {"independently_judged": True, "tasks": [task]}
    data = json.dumps(freeze).encode()
    run = {"freeze_sha256": hashlib.sha256(data).hexdigest(), "results": {task["id"]: result}}
    assert evaluate(data, run)["all"]["grounded"] == 1
    for invalid in (
        {"freeze_sha256": "wrong", "results": run["results"]},
        {"freeze_sha256": run["freeze_sha256"], "results": {}},
        {
            "freeze_sha256": run["freeze_sha256"],
            "results": {task["id"]: result | {"revision": HISTORICAL}},
        },
    ):
        with pytest.raises(ValueError):
            evaluate(data, invalid)
    for invalid_task in (
        task | {"answers": [[UNSUPPORTED_ID]]},
        task | {"judgments": {CLAIM_ID: {"verdict": "supported", "support_sets": [[STALE]]}}},
    ):
        invalid_data = json.dumps(freeze | {"tasks": [invalid_task]}).encode()
        with pytest.raises(ValueError):
            evaluate(
                invalid_data, run | {"freeze_sha256": hashlib.sha256(invalid_data).hexdigest()}
            )
    unreviewed = json.dumps(freeze | {"independently_judged": False}).encode()
    with pytest.raises(ValueError):
        evaluate(unreviewed, run | {"freeze_sha256": hashlib.sha256(unreviewed).hexdigest()})

    freeze_file = tmp_path / "freeze.json"
    run_file = tmp_path / "results.json"
    freeze_file.write_bytes(data)
    run_file.write_text(json.dumps(run))
    command = [
        sys.executable,
        "-B",
        "-m",
        "aethyme_eval.retrieval.evidence_grounding",
        str(freeze_file),
        str(run_file),
    ]
    completed = subprocess.run(command, capture_output=True, text=True, check=True)
    assert json.loads(completed.stdout)["all"]["grounded"] == 1
    run_file.write_text(json.dumps(run | {"freeze_sha256": "invalid"}))
    failed = subprocess.run(command, capture_output=True, text=True, check=False)
    assert failed.returncode == 2
    assert task["id"] not in failed.stderr
    assert failed.stdout == ""
