"""Count input visits rather than measuring noisy wall times."""

from types import SimpleNamespace

from aethyme_eval.runner import engine, report


class Counted(list):
    passes = 0

    def __iter__(self):
        self.passes += 1
        return super().__iter__()


def test_busy_scheduler_scans_trials_at_most_twice(tmp_path):
    slot = str(tmp_path / "slot")
    trials = Counted([dict(status="running", task="t", attempts=[{"slot": slot}])])
    trials.extend(dict(status="pending", arm="a") for _ in range(128))
    suite = SimpleNamespace(tasks={"t": SimpleNamespace(slots=[])})
    run = SimpleNamespace(state={"trials": trials, "halted": None}, slots=[(None, slot)], suite=suite)
    engine.fill_seats(run, launch=True)
    assert trials.passes <= 2


def test_preparation_failure_releases_slot_only_once(tmp_path, monkeypatch):
    slot = str(tmp_path / "slot")
    trials = [dict(status="prepared", attempts=[dict(slot=slot, outcome="infrastructure_error")])]
    trials.extend(dict(status="pending", arm="a", attempts=[]) for _ in range(2))
    run = SimpleNamespace(directory=tmp_path, state={"trials": trials, "halted": None},
                          slots=[(None, slot)], suite=None)

    def prepare(run, trial, path):
        current = dict(slot=str(path), outcome=None)
        trial["status"] = "prepared"
        trial["attempts"].append(current)
        return current

    monkeypatch.setattr(engine.attempt, "prepare", prepare)
    monkeypatch.setattr(engine, "finish", lambda run, trial: trial.update(status="pending"))
    monkeypatch.setattr(engine.state, "save", lambda *_: None)
    engine.fill_seats(run, launch=False)
    assert [t["status"] for t in trials] == ["pending", "prepared", "pending"]


def test_contrasts_do_not_rescan_table_per_arm():
    arms = [str(i) for i in range(20)]
    table = Counted(dict(arm=a, task="t", provider="p", repetition=1, success=True,
                         outcome="completed", turns=i) for i, a in enumerate(arms))
    result = report.contrasts(table, "0", arms, 42)
    assert list(result) == [f"{a} - 0" for a in arms[1:]]
    assert result["19 - 0"]["turns"]["mean"] == 19
    assert table.passes <= 1 + len(report.rows.MEASURES)


def test_scheduler_has_no_nested_trial_scan():
    import ast
    import inspect

    def nested_scans(source):
        for loop in ast.walk(ast.parse(source)):
            if isinstance(loop, ast.For):
                for node in ast.walk(loop):
                    if isinstance(node, ast.comprehension) and ast.dump(node.iter) == ast.dump(loop.iter):
                        yield node

    assert list(nested_scans("for t in trials: busy = {x for x in trials}"))
    assert not list(nested_scans(inspect.getsource(engine.fill_seats)))
