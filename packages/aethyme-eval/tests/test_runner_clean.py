import json

from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner.backend_fake import FakeBackend


def test_slot_with_foreign_files_is_refused_and_kept(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    precious = tmp_path / "work" / "slot-1" / "repo" / "results.md"
    precious.parent.mkdir(parents=True)
    precious.write_text("keep")
    assert run_suite(tmp_path, write_suite(tmp_path))[0] == 2
    assert precious.read_text() == "keep"
    assert "no runner marker" in capsys.readouterr().err


def test_clean_closes_own_tabs_and_removes_only_created_folders(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    existing = tmp_path / "work" / "slot-1"
    existing.mkdir(parents=True)
    bystander = tmp_path / "work" / "other"
    bystander.mkdir()
    closed = []
    monkeypatch.setattr(
        FakeBackend, "close", lambda self, spec, handle: closed.append(handle["tab_id"])
    )
    _, _, state = run_suite(tmp_path, write_suite(tmp_path), "--keep-slots")
    own = [
        a["handle"]["tab_id"] for t in state["trials"] for x in t["attempts"] for a in x["agents"]
    ]
    assert closed == own
    assert main(["run-clean", str(tmp_path / "run")]) == 0
    assert existing.is_dir() and list(existing.iterdir()) == [existing / ".work-slot.json"]
    assert bystander.is_dir()
    assert json.loads((tmp_path / "run" / "state.json").read_text())["claimed"] == [str(existing)]
