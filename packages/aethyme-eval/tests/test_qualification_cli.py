"""The local diagnostic must preserve evidence from parallel comparisons."""

import pytest

from aethyme_eval.qualification_cli import _read_json, _write_json


def test_results_are_create_only(tmp_path):
    output = tmp_path / "report.json"
    _write_json(output, {"accepted": False})
    with pytest.raises(FileExistsError):
        _write_json(output, {"accepted": True})
    assert _read_json(output) == {"accepted": False}
    assert list(tmp_path.iterdir()) == [output]


def test_ambiguous_evidence_is_rejected(tmp_path):
    record = tmp_path / "record.json"
    record.write_text('{"row":{"quality":0,"quality":1}}', encoding="utf-8")
    with pytest.raises(ValueError, match="duplicate key"):
        _read_json(record)
