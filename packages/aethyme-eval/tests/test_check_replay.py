from copy import deepcopy

import pytest

from scripts.check_replay import changed


@pytest.mark.parametrize("field", ["citations", "ranked", "status", "revision"])
def test_replay_changed(field):
    base = {
        "schema_version": 1,
        "split": "heldout",
        "git_head": "a",
        "revision": "r",
        "manifest_sha256": "x",
        "results": {
            "q": {"status": "ok", "revision": "r", "citations": ["a", "b"], "ranked": ["a", "b"]}
        },
    }
    other = deepcopy(base)
    assert not any(changed(base, other).values())
    other["results"]["q"][field] = ["b", "a"] if field in {"ranked", "citations"} else "new"
    assert changed(base, other)[field] == 1
    other["git_head"] = "y"
    with pytest.raises(ValueError):
        changed(base, other)
