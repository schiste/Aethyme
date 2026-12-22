import json

import pytest
from test_retrieval_monitor_rank import collector_arms

from aethyme_eval.retrieval.review_packet import worksheet


def test_reviewer_does_not_receive_existing_answers_or_arm_order():
    frozen, left, right = collector_arms(1)
    for arm in (left, right):
        for citation in arm["results"]["task-0"]["citations"]:
            citation.update(audience="public", origin="declared", excerpt="do not leak")
    packet = worksheet(frozen, left, right)
    assert packet == worksheet(frozen, right, left)
    assert not packet["release_authorized"]
    task = packet["tasks"][0]
    assert task["evidence"] == {} and task["answers"] == []
    assert task["grades"] and set(task["grades"].values()) == {None}
    assert "do not leak" not in json.dumps(packet)
    assert "binary_sha256" not in json.dumps(packet)
    left["results"]["task-0"]["citations"][0]["audience"] = "private"
    with pytest.raises(ValueError):
        worksheet(frozen, left, right)
