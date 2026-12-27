"""Client-side validation must fail before an invalid reply can drive another tool."""

import io
import json
from unittest.mock import Mock

import pytest

from aethyme_eval.runner.chau7 import Chau7Error, Client


@pytest.mark.parametrize("body", [
    "", "null", "[]", "{}", '{"jsonrpc":"1.0","id":1,"result":{}}',
    '{"jsonrpc":"2.0","id":true,"result":{}}',
    '{"jsonrpc":"2.0","id":2,"result":{}}',
    '{"jsonrpc":"2.0","id":1,"result":[]}',
    '{"jsonrpc":"2.0","id":1,"result":{"content":[false]}}',
    '{"jsonrpc":"2.0","id":1,"result":{"content":[{"text":123}]}}',
    '{"jsonrpc":"2.0","id":1,"result":{"isError":"false"}}',
])
def test_bad_tool_response_fails_once_and_clears_session(monkeypatch, body):
    response = io.BytesIO(body.encode())
    response.headers = {}
    call = Mock(return_value=response)
    monkeypatch.setattr("urllib.request.urlopen", call)
    client = Client("https://example.org", {})
    client.session = "old-session"
    with pytest.raises(Chau7Error):
        client.tool("tab_exec", {})
    assert client.session is None
    call.assert_called_once()


@pytest.mark.parametrize("content,expected", [
    ("hello", {"text": "hello"}), ('{"key":1}', {"key": 1}), ("[1]", {"items": [1]}),
])
def test_text_payloads_keep_their_shape(monkeypatch, content, expected):
    reply = {"jsonrpc": "2.0", "id": 1, "result": {"content": [{"text": content}]}}
    response = io.BytesIO(("event: message\ndata: " + json.dumps(reply) + "\n\n").encode())
    response.headers = {}
    monkeypatch.setattr("urllib.request.urlopen", Mock(return_value=response))
    client = Client("https://example.org", {})
    client.session = "active"
    assert client.tool("tab_output", {}) == expected


def test_empty_notification_reply_is_valid(monkeypatch):
    response = io.BytesIO()
    response.headers = {}
    monkeypatch.setattr("urllib.request.urlopen", Mock(return_value=response))
    assert Client("https://example.org", {}).send("notifications/initialized", {}, notify=True) is None


@pytest.mark.parametrize("tab", [True, [], {"x": 1}, "   "])
def test_bad_tab_handle_cannot_reach_execution(monkeypatch, tab):
    reply = {"jsonrpc": "2.0", "id": 1, "result": {"structuredContent": {"tab_id": tab}}}
    response = io.BytesIO(json.dumps(reply).encode())
    response.headers = {}
    monkeypatch.setattr("urllib.request.urlopen", Mock(return_value=response))
    client = Client("https://example.org", {})
    client.session = "active"
    with pytest.raises(Chau7Error):
        client.tool("tab_create", {})
