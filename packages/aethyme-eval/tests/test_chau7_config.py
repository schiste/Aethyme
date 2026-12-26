"""Chau7 endpoint validation and protection of diagnostics saved in runner state."""

import io
import json

import pytest

from aethyme_eval.runner.chau7 import Chau7Error, Client
from aethyme_eval.runner.chau7_config import load_endpoint


@pytest.mark.parametrize("invalid", [
    {"url": None}, {"url": "file:///tmp/test"}, {"url": "http://host:invalid"},
    {"url": "https://example.org", "headers": []},
    {"url": "https://example.org", "headers": {"Authorization": 5}},
    {"url": "https://example.org", "headers": {"X-Auth": "${TEST_VALUE}"}},
])
def test_config_refuses_invalid_settings(tmp_path, monkeypatch, invalid):
    monkeypatch.setenv("TEST_VALUE", "private-marker\ninvalid")
    path = tmp_path / "config.json"
    path.write_text(json.dumps(invalid))
    with pytest.raises(Chau7Error) as caught:
        load_endpoint(path)
    assert "private-marker" not in str(caught.value)


def test_empty_environment_uses_default(tmp_path, monkeypatch):
    path = tmp_path / "config.json"
    monkeypatch.setenv("TEST_VALUE", "")
    path.write_text(json.dumps({"url": "http://localhost", "headers": {"X": "${TEST_VALUE:-ok}"}}))
    assert load_endpoint(path) == ("http://localhost", {"X": "ok"})


@pytest.mark.parametrize("reply", [
    {"error": {"message": "private-marker"}},
    {"result": {"structuredContent": {"error": "private-marker"}}},
    {"result": {"isError": True, "content": [{"text": "private-marker"}]}},
])
def test_server_cannot_reflect_credentials_into_errors(monkeypatch, reply):
    response = io.BytesIO(json.dumps({"jsonrpc": "2.0", "id": 1, **reply}).encode())
    response.headers = {}
    monkeypatch.setattr("urllib.request.urlopen", lambda *a, **kw: response)
    client = Client("https://example.org", {"Authorization": "Bearer private-marker"})
    client.session = "session-marker"
    with pytest.raises(Chau7Error, match="refused") as caught:
        client.tool("tab_create", {})
    assert "private-marker" not in str(caught.value)


def test_authentication_headers_are_not_redirected(monkeypatch):
    def inspect(request, **kwargs):
        assert request.get_header("Authorization") == "Bearer private-marker"
        assert request.get_header("Mcp-session-id") == "session-marker"
        assert "Authorization" not in request.headers
        assert "Mcp-session-id" not in request.headers
        raise OSError("offline")

    monkeypatch.setattr("urllib.request.urlopen", inspect)
    client = Client("https://example.org", {"Authorization": "Bearer private-marker"})
    client.session = "session-marker"
    with pytest.raises(Chau7Error, match="offline|OSError"):
        client.send("initialize", {})
