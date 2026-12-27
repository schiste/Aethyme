import os
import subprocess
import time

import pytest

from aethyme_eval.shared.gitcmd import git, refuse_inside_git
from aethyme_eval.shared.proc import run_bounded


def test_timeout_stops_grandchildren(tmp_path):
    survivor = tmp_path / "survivor"
    result = run_bounded(["sh", "-c", f"(sleep 2; touch {survivor}) & wait"],
                         timeout=0.3, capture_output=True, text=True)
    time.sleep(2.5)
    assert result.returncode == 124
    assert not survivor.exists()


def test_refusal_ignores_inherited_git_dir_and_file_destinations(tmp_path, monkeypatch):
    repo = tmp_path / "repo"
    git("init", "-q", str(repo))
    (repo / "existing").write_text("x")
    with pytest.raises(SystemExit):
        refuse_inside_git(repo / "existing")
    monkeypatch.setenv("GIT_DIR", str(repo / ".git"))
    refuse_inside_git(tmp_path / "standalone")  # outside every work tree
