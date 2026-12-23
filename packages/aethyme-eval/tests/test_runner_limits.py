import json

from runner_support import run_suite, write_suite

from aethyme_eval.cli import main


def test_missing_or_exceeded_limits_start_no_agent(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path, limits="max_trials = 0\nmax_wall_seconds = 1\nmax_tokens = 1")
    code, _, state = run_suite(tmp_path, suite)
    assert code == 2 and state is None
    suite.write_text(suite.read_text().replace("[limits]", "[ignored]"))
    assert run_suite(tmp_path, suite)[0] == 2
    assert "no [limits]" in capsys.readouterr().err


def test_dry_run_launches_and_creates_nothing(tmp_path, capsys):
    suite = write_suite(tmp_path)
    code, report, state = run_suite(tmp_path, suite, "--dry-run")
    assert (code, report, state) == (0, None, None)
    assert not (tmp_path / "work").exists()
    assert "claude --model haiku --session-id" in capsys.readouterr().out


def test_token_limit_and_unknown_usage_stop_further_launches(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    for name, limit, script, reason in (
        ("over", 50, "success", "token_limit"),
        ("unknown", 100000, "no_tokens", "token_usage_unknown"),
    ):
        folder = tmp_path / name
        folder.mkdir()
        limits = f"max_trials = 3\nmax_wall_seconds = 60\nmax_tokens = {limit}\nmax_agents = 1"
        suite = write_suite(folder, limits=limits, fake=f'[fake.answer]\nattempts = ["{script}"]')
        suite.write_text(suite.read_text().replace("[suite]\n", "[suite]\nrepetitions = 3\n"))
        code, report, state = run_suite(folder, suite)
        assert code == 3 and report["halted"] == reason
        assert [t["status"] for t in state["trials"]].count("pending") == 2
        if name == "unknown":
            usage = state["trials"][0]["attempts"][0]["agents"][0]["usage"]
            assert usage["total"] is None and usage["input"] is None


def test_wall_limit_is_cumulative_across_resumes(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    run_suite(tmp_path, suite, "--until", "prepare")
    path = tmp_path / "run" / "state.json"
    state = json.loads(path.read_text())
    state["active_seconds"] = 61
    path.write_text(json.dumps(state))
    assert (
        main(
            [
                "run",
                str(suite),
                "--backend",
                "fake",
                "--run-dir",
                str(tmp_path / "run"),
                "--work-root",
                str(tmp_path / "work"),
            ]
        )
        == 3
    )
    assert json.loads((tmp_path / "run" / "report.json").read_text())["halted"] == "wall_limit"
