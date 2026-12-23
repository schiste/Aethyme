import json
import subprocess
import sys
from pathlib import Path

BROKER = Path(__file__).resolve().parents[1] / "benchmarks" / "broker"
sys.path.insert(0, str(BROKER))
import harness  # noqa: E402
import merge_queue  # noqa: E402
import score  # noqa: E402


def test_selftest_never_deletes_a_directory_it_did_not_create(tmp_path):
    (tmp_path / "mine").write_text("keep")
    result = subprocess.run([sys.executable, str(BROKER / "selftest.py"), str(tmp_path)],
                            capture_output=True, text=True, timeout=60)
    assert result.returncode != 0 and "refusing to delete" in result.stderr
    assert (tmp_path / "mine").read_text() == "keep"


def test_queue_reader_skips_a_line_still_being_written(tmp_path):
    log = tmp_path / "queue.jsonl"
    log.write_text(json.dumps({"task": "t01"}) + '\n{"task": "t0')
    assert merge_queue.read_jsonl(log) == [{"task": "t01"}]


def test_missing_slot_tokens_leave_the_arm_total_unknown(tmp_path):
    native = tmp_path / "s1" / "native"
    native.mkdir(parents=True)
    (native / "a.jsonl").write_text(json.dumps({"type": "assistant", "message": {
        "id": "m", "usage": {"input_tokens": 1, "output_tokens": 1,
                             "cache_read_input_tokens": 1, "cache_creation_input_tokens": 1}}}))
    result = score.score_telemetry(tmp_path, ["s1", "s2"])
    assert result["per_slot"]["s1"]["tokens"]["total"] == 4
    assert result["totals"]["tokens_total"] is None
    assert score.run_tokens({"tokenUsageState": "complete", "totalTokens": 0}) is None


def test_base_commit_ignores_the_machine_signing_settings(tmp_path, monkeypatch):
    config = tmp_path / "gitconfig"
    config.write_text("[commit]\n\tgpgsign = true\n[tag]\n\tgpgsign = true\n[gpg]\n\tprogram = false\n")
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(config))
    first = harness.make_playground(tmp_path / "a")[1]
    assert first == harness.make_playground(tmp_path / "b")[1]
