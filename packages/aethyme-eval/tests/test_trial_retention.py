import os

import pytest

from aethyme_eval.retrieval.trial_retention import DAY, rotate, store


def test_private_segment_retention(tmp_path):
    tmp_path.chmod(0o700)
    original = tmp_path / "command-metrics.jsonl"
    original.write_bytes(b"untouched")
    p = store(tmp_path, "trace", b"{}", 10)
    q = store(tmp_path, "aggregate", b"{}", 10)
    now = max(p.stat().st_mtime, q.stat().st_mtime) + 8 * DAY
    assert rotate(tmp_path, False, now)["segments_expired"] == 1 and p.exists()
    assert rotate(tmp_path, True, now)["bytes_removed"] == 2
    assert not p.exists() and q.exists()
    assert (
        rotate(tmp_path, True, now + 90 * DAY)["bytes_remaining"] == 0
        and original.read_bytes() == b"untouched"
    )


def test_retain_on_budget_or_link_error(tmp_path):
    tmp_path.chmod(0o700)
    p = store(tmp_path, "trace", b"{}", 3)
    with pytest.raises(ValueError):
        store(tmp_path, "trace", b"{}", 3)
    os.link(p, tmp_path / "unowned")
    with pytest.raises(ValueError):
        rotate(tmp_path, True)
    assert p.exists()
