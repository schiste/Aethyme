import json
from pathlib import Path

from aethyme_eval.cli import main
from aethyme_eval.runner.suite import load_suite

BROKER = Path(__file__).resolve().parents[1] / "benchmarks" / "broker"


def test_broker_suite_runs_an_arm_end_to_end_on_the_fake_backend(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = load_suite(BROKER / "suite.toml")
    assert [a for a in suite.arms.values() if a.opt_in] == [suite.arms["c"]]
    text = (BROKER / "suite.toml").read_text().replace("{suite_dir}", str(BROKER))
    text = text.replace("repetitions = 2", "repetitions = 1")
    text = text.replace("stall_seconds = 600", "poll_seconds = 0.1\nquiet_seconds = 0.2")
    (tmp_path / "suite.toml").write_text(text)
    code = main(
        [
            "run",
            str(tmp_path / "suite.toml"),
            "--backend",
            "fake",
            "--arm",
            "a",
            "--run-dir",
            str(tmp_path / "run"),
            "--work-root",
            str(tmp_path / "work"),
        ]
    )
    report = json.loads((tmp_path / "run" / "report.json").read_text())
    arm = report["arms"]["a"]
    assert code == 0 and (arm["judged"], arm["successes"]) == (1, 0)
    assert arm["metrics_over_ended_turns"]["tasks_passing_hidden"]["median"] == 0
    assert report["unsuccessful"][0]["outcome"] == "failed_task"
    assert not list((tmp_path / "work").glob("slot-*"))
