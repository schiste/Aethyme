import json

import pytest

from scripts.experiment_pins import artifact, digest, identity


def test_immutable_artifact(tmp_path):
    out = tmp_path / "pin"
    assert artifact(out, {"a": "b"}) == digest(out)
    with pytest.raises(FileExistsError):
        artifact(out, {})


def test_dirty_and_profile(monkeypatch, tmp_path):
    name = tmp_path / ".aethyme/knowledge/manifest.json"
    name.parent.mkdir(parents=True)
    name.write_bytes(b"test")
    inputs = tmp_path / "input"
    inputs.write_text(json.dumps({"revision": digest(name), "git_head": "head"}))
    profile = tmp_path / "profile"
    fields = {"cpu_ms": 100, "wall_ms": 100, "io_bytes": 10, "disk_bytes": 1, "rss_bytes": 5}
    profile.write_text(json.dumps(fields))
    files = {"manifest": inputs, "profile": profile}
    monkeypatch.setattr(
        "scripts.experiment_pins.subprocess.check_output",
        lambda args, **kw: "" if args[1] == "status" else "head",
    )
    assert identity(tmp_path, files)["profile"] == fields
    profile.write_text(json.dumps({**fields, "cpu_ms": True}))
    with pytest.raises(ValueError):
        identity(tmp_path, files)
    monkeypatch.setattr("scripts.experiment_pins.subprocess.check_output", lambda *a, **kw: "dirty")
    with pytest.raises(ValueError, match="dirty"):
        identity(tmp_path, files)
