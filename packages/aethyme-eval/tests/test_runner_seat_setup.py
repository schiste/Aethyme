"""Each seat contributes to the comparison, even when two seats use one CLI."""

import json
import os
from unittest.mock import patch

import pytest

from aethyme_eval.runner.fingerprint import differences, fingerprint
from aethyme_eval.runner.model import Arm


def agent(folder, slot):
    return dict(slot=slot, cli="claude", log_home=str(folder / slot), cwd=str(folder),
                repo=str(folder), path=f"/tools/{slot}", provider_args=[], env_names=[],
                launch_env={}, env_digest="stable")


@pytest.mark.parametrize("index", [0, 1])
def test_each_seat_can_invalidate_comparison(tmp_path, index):
    arms = {"a": Arm("a"), "b": Arm("b")}
    seats = [agent(tmp_path, "one"), agent(tmp_path, "two")]
    before = fingerprint(seats, arms["a"], "repo", live=False)
    assert fingerprint(seats[::-1], arms["a"], "repo", live=False) == before
    seats[index]["provider_args"] = ["private-argument"]
    after = fingerprint(seats, arms["b"], "repo", live=False)
    assert "private-argument" not in json.dumps(after)
    assert differences({"a": [before], "b": [after]}, arms) == ["launch differs between arms a and b"]
    arms["b"] = Arm("b", intends=("launch",))
    assert differences({"a": [before], "b": [after]}, arms) == []


def test_seats_use_their_own_executable_lookup_and_hook_configuration(tmp_path):
    seats = [agent(tmp_path, "one"), agent(tmp_path, "two")]
    (tmp_path / "one").mkdir()
    (tmp_path / "one/settings.json").write_text('{"hooks":{"PreToolUse":[]}}')
    with patch("aethyme_eval.runner.fingerprint.version") as version:
        version.side_effect = lambda binary, env: env["PATH"].split(os.pathsep)[0]
        record = fingerprint(seats, Arm("a"), "repo", live=True)
        assert sorted(record["cli"].values()) == ["/tools/one", "/tools/two"]
        assert sorted(row["names"] for row in record["hooks"].values()) == [[], ["PreToolUse"]]
        assert fingerprint(seats[::-1], Arm("a"), "repo", live=True) == record
        single = fingerprint(seats[:1], Arm("a"), "repo", live=True)
        assert single["cli"] == {"claude": "/tools/one"}
