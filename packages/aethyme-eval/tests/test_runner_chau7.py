import pytest
from fake_chau7 import serve

from aethyme_eval.runner.backend_chau7 import Chau7Backend
from aethyme_eval.runner.chau7 import Chau7Error

SPEC = {
    "key": "t.1.a1",
    "cwd": "/work/slot",
    "env": {"A": "b c"},
    "path": "",
    "argv": ["claude", "--model", "haiku"],
    "prompt_file": "/run/prompt.md",
}


@pytest.fixture
def chau7(tmp_path, monkeypatch):
    monkeypatch.setenv("FAKE_CHAU7_TOKEN", "very-secret")
    server = serve(tmp_path / "chau7.json")
    yield server, Chau7Backend(tmp_path / "chau7.json")
    server.shutdown()
    server.server_close()


def test_launch_is_one_create_and_one_exec_then_closes_only_that_tab(chau7):
    server, backend = chau7
    handles = []
    backend.launch(SPEC, handles.append)
    backend.close(SPEC, handles[0])
    assert [c[0] for c in server.calls] == ["tab_create", "tab_exec", "tab_close"]
    assert server.calls[1][1]["command"] == (
        "env A='b c' claude --model haiku \"$(cat /run/prompt.md)\""
    )
    assert server.calls[2][1] == {"tab_id": "tab-1", "force": True}


def test_lost_connection_reconnects_and_never_reveals_the_header(chau7):
    server, backend = chau7
    server.replies["tab_output"] = {"output": "working"}
    server.drop = 1
    with pytest.raises(Chau7Error) as caught:
        backend.observe(SPEC, {"tab_id": "tab-1"})
    assert "502" in str(caught.value) and "secret" not in str(caught.value)
    assert backend.observe(SPEC, {"tab_id": "tab-1"})["screen"] == "working"


def test_refused_tool_call_is_an_error(chau7):
    server, backend = chau7
    server.replies["tab_create"] = {"error": "tab limit reached"}
    with pytest.raises(Chau7Error, match="tab limit"):
        backend.launch(SPEC, [].append)
