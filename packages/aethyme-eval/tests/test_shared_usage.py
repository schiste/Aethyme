import json

from aethyme_eval.shared.usage import native_usage


def write(path, records):
    path.write_text("".join(json.dumps(record) + "\n" for record in records) + '{"torn')
    return path


def token_event(total):
    return {"type": "event_msg", "payload": {"type": "token_count", "info": {
        "last_token_usage": {"total_tokens": 1},
        "total_token_usage": {"input_tokens": total, "cached_input_tokens": 10,
                              "output_tokens": 5, "total_tokens": total + 5}}}}


def test_repeated_codex_totals_are_not_new_model_calls(tmp_path):
    log = write(tmp_path / "r.jsonl", [token_event(100), token_event(100), token_event(200)])
    usage = native_usage(log)
    assert (usage["model_calls"], usage["input"], usage["cached"], usage["total"]) == (2, 190, 10, 205)
    assert usage["cache_write"] is None


def test_claude_counts_each_message_once_and_keeps_gaps_unknown(tmp_path):
    message = {"id": "m1", "usage": {"input_tokens": 3, "output_tokens": 4},
               "content": [{"type": "tool_use", "id": "t1"}]}
    log = write(tmp_path / "c.jsonl", [{"type": "assistant", "message": message}] * 2)
    usage = native_usage(log)
    assert (usage["model_calls"], usage["tool_calls"], usage["output"]) == (1, 1, 4)
    assert usage["input"] is None and usage["cached"] is None and usage["total"] is None
