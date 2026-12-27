"""Client ownership lasts until a successful close, including on resume."""

import ast
import inspect
from unittest.mock import Mock

import pytest

from aethyme_eval.runner import backend_chau7 as backend

SPEC = {"key": "trial.1.a1", "cwd": "/work"}
HANDLE = {"tab_id": "tab-1"}


@pytest.fixture
def factory(monkeypatch):
    make = Mock(side_effect=lambda *_: Mock(tool=Mock(return_value=HANDLE)))
    monkeypatch.setattr(backend, "Client", make)
    monkeypatch.setattr(backend, "load_endpoint", lambda _: ("endpoint", {}))
    monkeypatch.setattr(backend, "shell_line", lambda _: "run")
    return make


def test_no_eager_cache_defaults():
    tree = ast.parse(inspect.getsource(backend.Chau7Backend))
    assert not [
        call for call in ast.walk(tree) if isinstance(call, ast.Call)
        and isinstance(call.func, ast.Attribute) and call.func.attr == "setdefault"
        and any(isinstance(arg, ast.Call) for arg in call.args)
    ]


def test_poll_reuses_one_owner_and_close_evicts(factory):
    runner = backend.Chau7Backend()
    for _ in range(10):
        runner.launch(SPEC, lambda _: None)
        for _ in range(5):
            runner.observe(SPEC, HANDLE)
        runner.close(SPEC, HANDLE)
        assert not runner.clients
    assert factory.call_count == 10


def test_resume_isolated_by_attempt_and_backend(factory):
    first, second = backend.Chau7Backend(), backend.Chau7Backend()
    other = dict(SPEC, key="trial.2.a1")
    first.observe(SPEC, HANDLE)
    first.observe(other, HANDLE)
    second.observe(SPEC, HANDLE)
    assert len(set([*first.clients.values(), *second.clients.values()])) == 3
    first.close(SPEC, HANDLE)
    assert set(first.clients) == {other["key"]}
    assert set(second.clients) == {SPEC["key"]}
    assert factory.call_count == 3


def test_refused_create_does_not_cache(factory):
    runner = backend.Chau7Backend()
    client = Mock()
    factory.side_effect = [client]
    client.tool.side_effect = backend.Chau7Error("refused")
    with pytest.raises(backend.Chau7Error):
        runner.launch(SPEC, lambda _: None)
    assert not runner.clients
    assert client.tool.call_count == 1


def test_failed_exec_and_close_retain_owner_for_explicit_retry(factory):
    runner = backend.Chau7Backend()
    client = Mock()
    factory.side_effect = lambda *_: client
    client.tool.side_effect = [HANDLE, backend.Chau7Error("exec"), backend.Chau7Error("close"), {}]
    saved = []
    with pytest.raises(backend.Chau7Error, match="exec"):
        runner.launch(SPEC, saved.append)
    assert saved == [HANDLE]
    with pytest.raises(backend.Chau7Error, match="close"):
        runner.close(SPEC, HANDLE)
    assert runner.clients[SPEC["key"]] is client
    runner.close(SPEC, HANDLE)
    assert not runner.clients
    assert factory.call_count == 1
    assert [call.args[0] for call in client.tool.call_args_list] == [
        "tab_create", "tab_exec", "tab_close", "tab_close"
    ]
