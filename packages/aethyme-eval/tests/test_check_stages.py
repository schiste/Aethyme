import pytest

from scripts.check_stages import score


def example():
    row = ["a", 1, 2, "id"]
    task = {
        "id": "q",
        "revision": "git",
        "knowledge_revision": "rev",
        "k": 1,
        "aliases": {},
        "grades": {"a": 1, "b": 1},
    }
    run = {
        "git_head": "git",
        "revision": "rev",
        "results": {
            "q": {
                "revision": "rev",
                "citations": [
                    dict(zip(("path", "start_line", "end_line", "id"), row, strict=True))
                ],
            }
        },
    }
    arm = {"candidates": [["b", 1, 3, "id2"], row], "shown": [row], "truncated": False}
    return (
        [task],
        run,
        [{"revision": "rev", "visible": arm["candidates"], "control": arm, "experiment": arm}],
    )


def test_projection_and_recall():
    result = score(*example())
    assert result["candidate_micro_recall"]["control"] == 1
    assert result["counts"]["control_projection_losses"] == 1
    assert result["counts"]["control_below_cutoff"] == 1


@pytest.mark.parametrize("key", ["revision", "truncated", "shown", "missing"])
def test_corrupt(key):
    tasks, run, records = example()
    if key == "revision":
        records[0]["revision"] = "stale"
    elif key == "missing":
        records.clear()
    else:
        records[0]["control"][key] = True if key == "truncated" else []
    with pytest.raises(ValueError):
        score(tasks, run, records)


def test_wrong_question_with_same_id():
    from scripts.check_stages import bind_tasks

    tasks, run, _ = example()
    tasks[0]["question"] = "replaced task"
    run["manifest_sha256"] = "0" * 64
    with pytest.raises(ValueError, match="ordered blind"):
        bind_tasks(tasks, run)
