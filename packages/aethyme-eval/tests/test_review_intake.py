import csv
import io
import json
from copy import deepcopy
from stat import S_IMODE

import pytest
from test_review_gate import fixture

from aethyme_eval.retrieval.review_gate import check
from aethyme_eval.retrieval.review_gate_schema import digest
from aethyme_eval.retrieval.review_intake import intake, main
from aethyme_eval.retrieval.review_intake_csv import COLUMNS


def evidence():
    registration, manifest, _, source = fixture()
    prompts = [
        {"id": case["id"], "question": f"Synthetic prompt {case['id']}"}
        for case in manifest["cases"]
    ]
    questions_bytes = json.dumps(prompts).encode()
    manifest_bytes = json.dumps(manifest).encode()
    registration["manifest_sha256"] = digest(manifest_bytes)
    registration["questions_sha256"] = digest(questions_bytes)
    rows = [
        {
            "id": case["id"],
            "question": prompt["question"],
            "proposed_revision": manifest["revision"],
            "applicable": "yes",
            "independence_group": case["group"],
            "answerability": "positive",
            "grades": '{"synthetic-span": 3}',
            "sufficient_sets": '[["synthetic-span"]]',
            "forbidden": "[]",
            "stale": "[]",
            "expected_outcome": "Synthetic verified statement",
            "notes": "",
        }
        for case, prompt in zip(manifest["cases"], prompts, strict=True)
    ]
    inputs = (json.dumps(registration).encode(), manifest_bytes, questions_bytes, source)
    return inputs, rows


def invoke(inputs, *sheets, **people):
    encoded = []
    for sheet in sheets:
        output = io.StringIO(newline="")
        writer = csv.DictWriter(output, fieldnames=COLUMNS)
        writer.writeheader()
        writer.writerows(sheet)
        encoded.append(output.getvalue().encode())
    identities = {
        "reviewer_a": "synthetic A",
        "reviewer_b": "synthetic B",
        "operator": "synthetic operator",
        "adjudicator": "synthetic C",
    }
    return intake(*inputs, encoded, **(identities | people))


def test_adjudicate_then_pass_existing_gate(tmp_path, monkeypatch, capsys):
    inputs, first = evidence()
    second = deepcopy(first)
    second[0]["expected_outcome"] = "Different synthetic statement"
    labels = invoke(inputs, first, list(reversed(second)), [first[0]])
    assert labels[0]["adjudication"]["judgment"]["expected_outcome"] == first[0]["expected_outcome"]
    assert "adjudication" not in labels[1]
    registration, manifest, _, source = inputs
    labels_bytes = json.dumps(labels).encode()
    freeze = json.dumps(
        {
            "registration_sha256": digest(registration),
            "manifest_sha256": digest(manifest),
            "labels_sha256": digest(labels_bytes),
            "operator": "synthetic operator",
            "decision": "signed_off",
            "external_attestation_reference": "synthetic fixture only",
        }
    ).encode()
    result = check(registration, manifest, labels_bytes, freeze, source)
    assert result["eligible_for_independent_comparison"]
    assert result["release_authorized"] is False
    input_paths = []
    for name, content in zip(
        ("registration", "manifest", "questions", "source"), inputs, strict=True
    ):
        path = tmp_path / name
        path.write_bytes(content)
        input_paths.append(path)
    for name, sheet in (
        ("first.csv", first),
        ("second.csv", second),
        ("decisions.csv", [first[0]]),
    ):
        path = tmp_path / name
        with path.open("w", newline="", encoding="utf-8") as file:
            writer = csv.DictWriter(file, fieldnames=COLUMNS)
            writer.writeheader()
            writer.writerows(sheet)
        input_paths.append(path)
    output = tmp_path / "labels.json"
    monkeypatch.setattr(
        "sys.argv",
        [
            "review_intake",
            *map(str, input_paths),
            "--reviewer-a",
            "synthetic A",
            "--reviewer-b",
            "synthetic B",
            "--operator",
            "synthetic operator",
            "--adjudicator",
            "synthetic C",
            "--attest-independent-blind-review",
            "--output",
            str(output),
        ],
    )
    assert main() == 0
    assert S_IMODE(output.stat().st_mode) == 0o600
    assert json.loads(output.read_bytes()) == labels
    assert capsys.readouterr().out == ""
    original = output.read_bytes()
    with pytest.raises(SystemExit) as error:
        main()
    assert error.value.code == 2
    assert output.read_bytes() == original


def test_reject_incomplete_inconsistent_and_dependent_reviews():
    inputs, first = evidence()
    for updates in (
        {"expected_outcome": "TBD"},
        {"grades": ""},
        {"sufficient_sets": "[]"},
        {"grades": '{"synthetic-span": 3, "synthetic-span": 0}'},
        {"question": "different"},
        {"applicable": "no"},
        {"independence_group": "other"},
        {"proposed_revision": "b" * 40},
        {"forbidden": '["synthetic-span"]'},
    ):
        second = deepcopy(first)
        second[0].update(updates)
        with pytest.raises(ValueError):
            invoke(inputs, first, second, [first[0]])
    for second, adjudication in (
        (first[:-1], []),
        (first + [first[0]], []),
        (first, [first[0]]),
        ([first[0] | {"expected_outcome": "Different statement"}, *first[1:]], []),
    ):
        with pytest.raises(ValueError):
            invoke(inputs, first, second, adjudication)
    for people in (
        {"reviewer_b": " Synthetic A "},
        {"operator": "synthetic B"},
        {"reviewer_a": "author"},
        {"adjudicator": "synthetic A"},
        {"operator": "pending"},
    ):
        with pytest.raises(ValueError):
            invoke(inputs, first, first, [], **people)
